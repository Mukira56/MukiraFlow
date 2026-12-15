//! Pure parsers for Linux system files. Compiled on every platform so the
//! logic is unit-tested in Windows CI as well.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::report::{DisplayServer, InputDeviceKind};

/// `EV_REP` bit in the `B: EV=` bitmask.
const EV_REP: u64 = 1 << 0x14;

/// One device block from `/proc/bus/input/devices`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProcInputDevice {
    pub name: String,
    pub event_node: Option<String>,
    pub kind: InputDeviceKind,
}

pub(crate) fn parse_proc_input_devices(text: &str) -> Vec<ProcInputDevice> {
    text.split("\n\n")
        .filter_map(|block| {
            let mut name = None;
            let mut handlers: Vec<&str> = Vec::new();
            let mut ev = 0u64;
            for line in block.lines() {
                if let Some(rest) = line.strip_prefix("N: Name=") {
                    name = Some(rest.trim().trim_matches('"').to_owned());
                } else if let Some(rest) = line.strip_prefix("H: Handlers=") {
                    handlers = rest.split_whitespace().collect();
                } else if let Some(rest) = line.strip_prefix("B: EV=") {
                    ev = u64::from_str_radix(rest.trim(), 16).unwrap_or(0);
                }
            }
            let name = name?;
            let event_node = handlers
                .iter()
                .find(|h| h.starts_with("event"))
                .map(|h| format!("/dev/input/{h}"));
            let kind = if handlers.iter().any(|h| h.starts_with("mouse")) {
                InputDeviceKind::Pointer
            } else if handlers.contains(&"kbd") && ev & EV_REP != 0 {
                InputDeviceKind::Keyboard
            } else {
                InputDeviceKind::Other
            };
            Some(ProcInputDevice {
                name,
                event_node,
                kind,
            })
        })
        .collect()
}

/// GID of `group` from `/etc/group` contents.
pub(crate) fn group_gid(etc_group: &str, group: &str) -> Option<u32> {
    etc_group.lines().find_map(|line| {
        let mut f = line.split(':');
        (f.next()? == group).then_some(())?;
        f.next()?; // password
        f.next()?.parse().ok()
    })
}

/// `PRETTY_NAME` from `/etc/os-release`.
pub(crate) fn os_release_pretty_name(text: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map(|v| v.trim().trim_matches('"').to_owned())
}

/// Decide the display server from session environment variables.
/// `XDG_SESSION_TYPE` is authoritative when present; on Wayland sessions
/// `DISPLAY` is usually also set (Xwayland), so `WAYLAND_DISPLAY` wins
/// over `DISPLAY`.
pub(crate) fn display_server(
    session_type: Option<&str>,
    wayland_display: Option<&str>,
    x11_display: Option<&str>,
) -> DisplayServer {
    match session_type {
        Some("wayland") => return DisplayServer::Wayland,
        Some("x11") => return DisplayServer::X11,
        Some("tty") => return DisplayServer::Tty,
        _ => {}
    }
    if wayland_display.is_some_and(|s| !s.is_empty()) {
        DisplayServer::Wayland
    } else if x11_display.is_some_and(|s| !s.is_empty()) {
        DisplayServer::X11
    } else {
        DisplayServer::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"I: Bus=0019 Vendor=0000 Product=0001 Version=0000
N: Name="Power Button"
P: Phys=PNP0C0C/button/input0
H: Handlers=kbd event0
B: PROP=0
B: EV=3
B: KEY=10000000000000 0

I: Bus=0011 Vendor=0001 Product=0001 Version=ab41
N: Name="AT Translated Set 2 keyboard"
P: Phys=isa0060/serio0/input0
H: Handlers=sysrq kbd leds event3
B: PROP=0
B: EV=120013
B: KEY=402000000 3803078f800d001 feffffdfffefffff fffffffffffffffe

I: Bus=0018 Vendor=06cb Product=7e7e Version=0100
N: Name="SYNA8004:00 06CB:CD8B Touchpad"
H: Handlers=mouse1 event7
B: PROP=5
B: EV=1b
"#;

    #[test]
    fn classifies_proc_input_devices() {
        let d = parse_proc_input_devices(SAMPLE);
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].name, "Power Button");
        assert_eq!(d[0].kind, InputDeviceKind::Other);
        assert_eq!(d[1].kind, InputDeviceKind::Keyboard);
        assert_eq!(d[1].event_node.as_deref(), Some("/dev/input/event3"));
        assert_eq!(d[2].kind, InputDeviceKind::Pointer);
        assert_eq!(d[2].event_node.as_deref(), Some("/dev/input/event7"));
    }

    #[test]
    fn finds_group_gid() {
        let g = "root:x:0:\ninput:x:104:alice,bob\ninputx:x:9:\n";
        assert_eq!(group_gid(g, "input"), Some(104));
        assert_eq!(group_gid(g, "plugdev"), None);
    }

    #[test]
    fn parses_os_release() {
        let t = "NAME=\"Parrot Security\"\nPRETTY_NAME=\"Parrot Security 6.1 (lorikeet)\"\n";
        assert_eq!(
            os_release_pretty_name(t).as_deref(),
            Some("Parrot Security 6.1 (lorikeet)")
        );
    }

    #[test]
    fn display_server_precedence() {
        use DisplayServer::*;
        assert_eq!(display_server(Some("wayland"), None, Some(":0")), Wayland);
        assert_eq!(display_server(Some("x11"), Some("wayland-0"), None), X11);
        assert_eq!(display_server(None, Some("wayland-0"), Some(":0")), Wayland);
        assert_eq!(display_server(None, None, Some(":0")), X11);
        assert_eq!(display_server(Some("tty"), None, None), Tty);
        assert_eq!(display_server(None, None, None), Unknown);
    }
}
