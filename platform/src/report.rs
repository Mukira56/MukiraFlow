//! Serializable environment report. The desktop UI mirrors these types in
//! `apps/desktop/src/types.ts`; keep the two in sync.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct EnvironmentReport {
    pub os: String,
    pub arch: String,
    pub hostname: Option<String>,
    pub linux: Option<LinuxReport>,
    pub windows: Option<WindowsReport>,
    /// Problems and notes derived from the raw data, most severe first.
    pub findings: Vec<Finding>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Blocks a core feature until fixed.
    Blocker,
    /// Degrades a feature or needs attention.
    Warning,
    Info,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub severity: Severity,
    /// Stable identifier, e.g. `linux.uinput.no_access`.
    pub code: &'static str,
    pub message: String,
}

impl Finding {
    pub fn new(severity: Severity, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            severity,
            code,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DisplayServer {
    Wayland,
    X11,
    Tty,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceAccess {
    /// Opened successfully with the access we need.
    Ok,
    PermissionDenied,
    Missing,
    /// Some other error; see logs.
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InputDeviceKind {
    Keyboard,
    Pointer,
    Other,
}

#[derive(Debug, Clone, Serialize)]
pub struct InputDevice {
    pub name: String,
    /// e.g. `/dev/input/event3`
    pub node: Option<String>,
    pub kind: InputDeviceKind,
    pub access: DeviceAccess,
}

#[derive(Debug, Clone, Serialize)]
pub struct LinuxReport {
    pub distro: Option<String>,
    pub kernel: Option<String>,
    pub display_server: DisplayServer,
    pub session_type: Option<String>,
    pub desktop: Option<String>,
    pub wayland_display: Option<String>,
    pub x11_display: Option<String>,
    pub is_root: bool,
    pub in_input_group: bool,
    pub uinput: DeviceAccess,
    pub input_devices: Vec<InputDevice>,
    /// Clipboard helper executables found on `PATH`.
    pub clipboard_tools: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum IntegrityLevel {
    Untrusted,
    Low,
    Medium,
    High,
    System,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct Monitor {
    pub device: String,
    pub primary: bool,
    /// Bounds in virtual-desktop physical pixels.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub dpi: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WindowsReport {
    pub product: Option<String>,
    pub display_version: Option<String>,
    pub build: Option<u32>,
    pub ubr: Option<u32>,
    pub integrity: IntegrityLevel,
    pub remote_session: bool,
    pub per_monitor_dpi_aware: bool,
    pub monitors: Vec<Monitor>,
}
