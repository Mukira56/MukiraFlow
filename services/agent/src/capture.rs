//! Platform selection for edge capture and injection.

use mf_platform::input::{CaptureEvent, Injector};
use mf_protocol::{Point, Rect, Side};
use tokio::sync::mpsc;

/// The active capture backend, if any.
#[derive(Debug)]
pub enum CaptureCtl {
    #[cfg(windows)]
    Hooks(mf_platform::input::windows_input::WindowsCapture),
    /// Linux: XDG InputCapture portal + libei.
    #[cfg(target_os = "linux")]
    Portal(mf_platform::input::linux_capture::LinuxCapture),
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
            #[cfg(target_os = "linux")]
            CaptureCtl::Portal(c) => c.set_sides(sides),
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
            #[cfg(target_os = "linux")]
            CaptureCtl::Portal(c) => c.release(at),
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
            #[cfg(target_os = "linux")]
            CaptureCtl::Portal(c) => c.desktop(),
            CaptureCtl::Unavailable(r) => *r,
            #[cfg(test)]
            CaptureCtl::Scripted { desktop, .. } => *desktop,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            #[cfg(windows)]
            CaptureCtl::Hooks(_) => "low-level hooks",
            #[cfg(target_os = "linux")]
            CaptureCtl::Portal(_) => "InputCapture portal",
            CaptureCtl::Unavailable(_) => "unavailable",
            #[cfg(test)]
            CaptureCtl::Scripted { .. } => "scripted",
        }
    }
}

/// Fallback desktop size when the platform cannot tell us.
#[cfg(not(windows))]
const FALLBACK_DESKTOP: Rect = Rect::new(0, 0, 1920, 1080);

pub type Later = std::pin::Pin<Box<dyn std::future::Future<Output = CaptureCtl> + Send>>;

/// Start capture and create the injector for this platform.
pub fn start(
    events: mpsc::Sender<CaptureEvent>,
) -> (CaptureCtl, Option<Box<dyn Injector>>, Option<Later>) {
    #[cfg(target_os = "linux")]
    {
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
        (
            CaptureCtl::Unavailable(desktop),
            injector,
            Some(Box::pin(linux_capture(events, desktop))),
        )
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
        (capture, injector, None)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        drop(events);
        (CaptureCtl::Unavailable(FALLBACK_DESKTOP), None, None)
    }
}

/// Linux capture through the InputCapture portal. Experimental and opt-in
/// (`MUKIRAFLOW_CAPTURE=portal`) until it has been verified on hardware:
/// the portal shows a permission dialog, and the agent waits up to 60 s for
/// it before continuing without capture.
#[cfg(target_os = "linux")]
async fn linux_capture(events: mpsc::Sender<CaptureEvent>, desktop: Rect) -> CaptureCtl {
    if std::env::var("MUKIRAFLOW_CAPTURE").as_deref() != Ok("portal") {
        tracing::info!(
            "sharing this machine's keyboard and mouse is off (experimental: set MUKIRAFLOW_CAPTURE=portal)"
        );
        return CaptureCtl::Unavailable(desktop);
    }
    let start = mf_platform::input::linux_capture::start(events);
    match tokio::time::timeout(std::time::Duration::from_secs(60), start).await {
        Ok(Ok(c)) => {
            tracing::info!(desktop = ?c.desktop(), "input capture ready (InputCapture portal)");
            CaptureCtl::Portal(c)
        }
        Ok(Err(e)) => {
            tracing::error!(error = %e, "input capture unavailable");
            CaptureCtl::Unavailable(desktop)
        }
        Err(_) => {
            tracing::error!("the InputCapture permission dialog was not answered within 60 s");
            CaptureCtl::Unavailable(desktop)
        }
    }
}
