//! Platform selection for edge capture and injection.

use mf_platform::input::{CaptureEvent, Injector};
use mf_protocol::{Point, Rect, Side};
use tokio::sync::mpsc;

/// The active capture backend, if any.
#[derive(Debug)]
pub enum CaptureCtl {
    #[cfg(windows)]
    Hooks(mf_platform::input::windows_input::WindowsCapture),
    /// No capture: this machine can be controlled but cannot share its own
    /// keyboard and mouse.
    Unavailable(Rect),
    /// Test double: records what the engine asks of the capture backend.
    #[cfg(test)]
    Scripted {
        desktop: Rect,
        log: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    },
}

impl CaptureCtl {
    pub fn set_sides(&self, sides: &[Side]) {
        match self {
            #[cfg(windows)]
            CaptureCtl::Hooks(c) => c.set_sides(sides),
            CaptureCtl::Unavailable(_) => {
                let _ = sides;
            }
            #[cfg(test)]
            CaptureCtl::Scripted { log, .. } => {
                let s: Vec<&str> = sides.iter().map(|s| s.as_str()).collect();
                if let Ok(mut l) = log.lock() {
                    l.push(format!("sides {}", s.join(",")));
                }
            }
        }
    }

    pub fn release(&self, at: Point) {
        match self {
            #[cfg(windows)]
            CaptureCtl::Hooks(c) => c.release(at),
            CaptureCtl::Unavailable(_) => {
                let _ = at;
            }
            #[cfg(test)]
            CaptureCtl::Scripted { log, .. } => {
                if let Ok(mut l) = log.lock() {
                    l.push(format!("release {} {}", at.x, at.y));
                }
            }
        }
    }

    pub fn desktop(&self) -> Rect {
        match self {
            #[cfg(windows)]
            CaptureCtl::Hooks(c) => c.desktop(),
            CaptureCtl::Unavailable(r) => *r,
            #[cfg(test)]
            CaptureCtl::Scripted { desktop, .. } => *desktop,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            #[cfg(windows)]
            CaptureCtl::Hooks(_) => "low-level hooks",
            CaptureCtl::Unavailable(_) => "unavailable",
            #[cfg(test)]
            CaptureCtl::Scripted { .. } => "scripted",
        }
    }
}

/// Fallback desktop size when the platform cannot tell us.
const FALLBACK_DESKTOP: Rect = Rect::new(0, 0, 1920, 1080);

/// Start capture and create the injector for this platform.
#[allow(clippy::unused_async)] // the portal backend (Linux capture) awaits
pub async fn start(events: mpsc::Sender<CaptureEvent>) -> (CaptureCtl, Option<Box<dyn Injector>>) {
    #[cfg(target_os = "linux")]
    {
        // Linux capture (InputCapture portal) is not wired yet: this machine
        // can be controlled, but does not share its own keyboard and mouse.
        drop(events);
        let desktop = mf_platform::input::linux_desktop::detect().unwrap_or_else(|| {
            tracing::warn!(
                ?FALLBACK_DESKTOP,
                "could not detect the desktop size; assuming"
            );
            FALLBACK_DESKTOP
        });
        let injector: Option<Box<dyn Injector>> =
            match mf_platform::input::uinput::UinputInjector::new(desktop) {
                Ok(i) => {
                    tracing::info!(?desktop, "input injection ready (uinput)");
                    Some(Box::new(i))
                }
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        "cannot open /dev/uinput: other computers cannot control this one (see docs/BUILDING_LINUX.md)"
                    );
                    None
                }
            };
        (CaptureCtl::Unavailable(desktop), injector)
    }
    #[cfg(windows)]
    {
        use mf_platform::input::windows_input::{SendInputInjector, WindowsCapture};
        let capture = match WindowsCapture::start(events) {
            Ok(c) => CaptureCtl::Hooks(c),
            Err(e) => {
                tracing::error!(error = %e, "input hooks unavailable");
                CaptureCtl::Unavailable(mf_platform::input::windows_input::virtual_desktop())
            }
        };
        let injector: Option<Box<dyn Injector>> = Some(Box::new(SendInputInjector::new()));
        (capture, injector)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        drop(events);
        (CaptureCtl::Unavailable(FALLBACK_DESKTOP), None)
    }
}
