//! Linux input capture through the XDG InputCapture portal and libei.
//!
//! Wayland does not let ordinary clients see the global pointer position or
//! grab input. The InputCapture portal (KDE Plasma 6.1+, GNOME 45+) is the
//! sanctioned mechanism: the client places *pointer barriers* on screen
//! edges; when the user pushes the pointer through one, the compositor stops
//! delivering input locally, emits `Activated` with the cursor position, and
//! streams the physical input to the client through an EI (libei)
//! connection. `Release` hands input back and warps the cursor to a
//! position we choose.
//!
//! We only place barriers on edges that have a connected peer behind them
//! and disable capture entirely while no peer is connected.

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::os::unix::net::UnixStream;

use ashpd::desktop::Session;
use ashpd::desktop::input_capture::{
    ActivatedBarrier, Barrier, Capabilities, CreateSessionOptions, InputCapture, ReleaseOptions,
    StartOptions,
};
use futures_util::StreamExt;
use mf_input_core::keymap;
use mf_protocol::{HidUsage, MouseButton, Point, Rect, Side};
use reis::ei;
use reis::event::{DeviceCapability, EiEvent};
use tokio::sync::{mpsc, watch};

use super::{CaptureEvent, EmergencyChord};

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("InputCapture portal: {0}")]
    Portal(#[from] ashpd::Error),
    #[error("EI connection: {0}")]
    Ei(String),
    #[error("the portal reported no screen zones")]
    NoZones,
}

#[derive(Debug)]
enum Command {
    SetSides(Vec<Side>),
    Release(Point),
}

/// Handle to the capture task.
#[derive(Debug, Clone)]
pub struct LinuxCapture {
    cmd: mpsc::Sender<Command>,
    desktop: watch::Receiver<Rect>,
}

impl LinuxCapture {
    pub fn set_sides(&self, sides: &[Side]) {
        let _ = self.cmd.try_send(Command::SetSides(sides.to_vec()));
    }

    pub fn release(&self, at: Point) {
        let _ = self.cmd.try_send(Command::Release(at));
    }

    pub fn desktop(&self) -> Rect {
        *self.desktop.borrow()
    }
}

fn bounding_box(regions: &[ashpd::desktop::input_capture::Region]) -> Option<Rect> {
    let mut it = regions.iter();
    let first = it.next()?;
    let (mut x0, mut y0) = (first.x_offset(), first.y_offset());
    let (mut x1, mut y1) = (
        x0 + first.width() as i32 - 1,
        y0 + first.height() as i32 - 1,
    );
    for r in it {
        x0 = x0.min(r.x_offset());
        y0 = y0.min(r.y_offset());
        x1 = x1.max(r.x_offset() + r.width() as i32 - 1);
        y1 = y1.max(r.y_offset() + r.height() as i32 - 1);
    }
    Some(Rect::new(x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

/// Barriers on the outer edges of the desktop for the given sides.
fn barriers(
    regions: &[ashpd::desktop::input_capture::Region],
    desk: Rect,
    sides: &[Side],
) -> (Vec<Barrier>, HashMap<u32, Side>) {
    let mut out = Vec::new();
    let mut map = HashMap::new();
    for (n, r) in regions.iter().enumerate() {
        let (x, y) = (r.x_offset(), r.y_offset());
        let (w, h) = (r.width() as i32, r.height() as i32);
        for (k, side) in [Side::Left, Side::Right, Side::Above, Side::Below]
            .into_iter()
            .enumerate()
        {
            if !sides.contains(&side) {
                continue;
            }
            // Barriers lie on the left/top edge of their pixel, so the right
            // edge of a zone is at x + w and the bottom edge at y + h (spec
            // example: right edge of a 1920-wide zone at 1920 is x = 3840).
            // Each must lie on the outer boundary of the whole desktop.
            let pos = match side {
                Side::Left if x == desk.x => (x, y, x, y + h - 1),
                Side::Right if x + w - 1 == desk.right() => (x + w, y, x + w, y + h - 1),
                Side::Above if y == desk.y => (x, y, x + w - 1, y),
                Side::Below if y + h - 1 == desk.bottom() => (x, y + h, x + w - 1, y + h),
                _ => continue,
            };
            let id = (n * 4 + k + 1) as u32;
            if let Some(bid) = NonZeroU32::new(id) {
                out.push(Barrier::new(bid, pos));
                map.insert(id, side);
            }
        }
    }
    (out, map)
}

/// Which edge a cursor position is on (fallback when the barrier id is unknown).
fn nearest_side(desk: Rect, p: Point, sides: &[Side]) -> Option<Side> {
    sides.iter().copied().min_by_key(|s| match s {
        Side::Left => (p.x - desk.x).abs(),
        Side::Right => (desk.right() - p.x).abs(),
        Side::Above => (p.y - desk.y).abs(),
        Side::Below => (desk.bottom() - p.y).abs(),
    })
}

fn button_of(code: u32) -> Option<MouseButton> {
    match code {
        0x110 => Some(MouseButton::Left),
        0x111 => Some(MouseButton::Right),
        0x112 => Some(MouseButton::Middle),
        0x113 | 0x116 => Some(MouseButton::Back),
        0x114 | 0x115 => Some(MouseButton::Forward),
        _ => None,
    }
}

/// Smooth scrolling (touchpads) arrives in logical pixels; libinput's
/// convention is 15 px per wheel detent, i.e. 8 units of 1/120 per pixel.
const SCROLL_UNITS_PER_PIXEL: f32 = 8.0;

/// Start capture. Fails if the portal is unavailable or the user declined.
///
/// The portal session and the EI event loop live on their own thread with a
/// single-threaded runtime: the EI stream is not `Send`, and keeping capture
/// apart means a slow portal call can never delay the rest of the agent.
pub async fn start(events: mpsc::Sender<CaptureEvent>) -> Result<LinuxCapture, CaptureError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("mf-capture".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = tx.send(Err(CaptureError::Ei(e.to_string())));
                    return;
                }
            };
            rt.block_on(async move {
                match setup(events).await {
                    Ok((handle, event_loop)) => {
                        let _ = tx.send(Ok(handle));
                        // Runs until the handle is dropped.
                        event_loop.await;
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                    }
                }
            });
        })
        .map_err(|e| CaptureError::Ei(e.to_string()))?;
    rx.await
        .map_err(|_| CaptureError::Ei("capture thread exited".into()))?
}

async fn setup(
    events: mpsc::Sender<CaptureEvent>,
) -> Result<(LinuxCapture, impl Future<Output = ()>), CaptureError> {
    let portal = InputCapture::new().await?;
    let caps = Capabilities::KEYBOARD | Capabilities::POINTER;
    let session: Session<InputCapture> = match portal.create_session2(Default::default()).await {
        Ok(session) => {
            portal
                .start(
                    &session,
                    None,
                    StartOptions::default().set_capabilities(caps),
                )
                .await?
                .response()?;
            session
        }
        Err(ashpd::Error::RequiresVersion(_, _)) => {
            portal
                .create_session(None, CreateSessionOptions::default().set_capabilities(caps))
                .await?
                .0
        }
        Err(e) => return Err(e.into()),
    };
    tracing::info!(version = portal.version(), "InputCapture session created");

    let zones = portal
        .zones(&session, Default::default())
        .await?
        .response()?;
    let desk = bounding_box(zones.regions()).ok_or(CaptureError::NoZones)?;
    tracing::info!(?desk, zones = zones.regions().len(), "desktop zones");

    let fd = portal.connect_to_eis(&session, Default::default()).await?;
    let ctx =
        ei::Context::new(UnixStream::from(fd)).map_err(|e| CaptureError::Ei(e.to_string()))?;
    let (_conn, ei_events) = ctx
        .handshake_tokio("mukiraflow", ei::handshake::ContextType::Receiver)
        .await
        .map_err(|e| CaptureError::Ei(e.to_string()))?;

    let (cmd_tx, cmd_rx) = mpsc::channel(32);
    let (desk_tx, desk_rx) = watch::channel(desk);
    let event_loop = run(
        portal, session, ctx, ei_events, zones, desk, desk_tx, cmd_rx, events,
    );
    Ok((
        LinuxCapture {
            cmd: cmd_tx,
            desktop: desk_rx,
        },
        event_loop,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn run(
    portal: InputCapture,
    session: Session<InputCapture>,
    ctx: ei::Context,
    mut ei_events: reis::tokio::EiConvertEventStream,
    mut zones: ashpd::desktop::input_capture::Zones,
    mut desk: Rect,
    desk_tx: watch::Sender<Rect>,
    mut cmds: mpsc::Receiver<Command>,
    out: mpsc::Sender<CaptureEvent>,
) {
    let (mut activated, mut deactivated, mut disabled, mut zones_changed) = match (
        portal.receive_activated().await,
        portal.receive_deactivated().await,
        portal.receive_disabled().await,
        portal.receive_zones_changed().await,
    ) {
        (Ok(a), Ok(d), Ok(x), Ok(z)) => (a, d, x, z),
        _ => {
            tracing::error!("could not subscribe to InputCapture signals");
            return;
        }
    };

    let mut sides: Vec<Side> = Vec::new();
    let mut barrier_sides: HashMap<u32, Side> = HashMap::new();
    let mut enabled = false;
    let mut activation: Option<u32> = None;
    let mut chord = EmergencyChord::default();

    // (Re)apply barriers for `sides`, enabling or disabling capture.
    macro_rules! apply_barriers {
        () => {{
            if enabled {
                let _ = portal.disable(&session, Default::default()).await;
                enabled = false;
            }
            if !sides.is_empty() {
                let (list, map) = barriers(zones.regions(), desk, &sides);
                barrier_sides = map;
                match portal
                    .set_pointer_barriers(&session, &list, zones.zone_set(), Default::default())
                    .await
                    .and_then(|r| r.response())
                {
                    Ok(resp) if !resp.failed_barriers().is_empty() => {
                        tracing::warn!(failed = ?resp.failed_barriers(), "some pointer barriers were refused");
                    }
                    Ok(_) => {}
                    Err(e) => tracing::error!(error = %e, "SetPointerBarriers failed"),
                }
                match portal.enable(&session, Default::default()).await {
                    Ok(()) => {
                        enabled = true;
                        tracing::info!(?sides, "edge capture enabled");
                    }
                    Err(e) => tracing::error!(error = %e, "enabling input capture failed"),
                }
            }
        }};
    }

    let emit = |ev: CaptureEvent| {
        if out.try_send(ev).is_err() {
            tracing::warn!("capture event queue full; event dropped");
        }
    };

    loop {
        tokio::select! {
            cmd = cmds.recv() => match cmd {
                None => break,
                Some(Command::SetSides(s)) => {
                    if s != sides {
                        sides = s;
                        apply_barriers!();
                    }
                }
                Some(Command::Release(at)) => {
                    if let Some(id) = activation.take() {
                        let opts = ReleaseOptions::default()
                            .set_activation_id(id)
                            .set_cursor_position((f64::from(at.x), f64::from(at.y)));
                        if let Err(e) = portal.release(&session, opts).await {
                            tracing::error!(error = %e, "Release failed");
                        }
                        chord.reset();
                        // Re-arm the barriers for the next crossing.
                        if let Err(e) = portal.enable(&session, Default::default()).await {
                            tracing::warn!(error = %e, "re-enabling capture failed");
                        }
                    }
                }
            },
            Some(a) = activated.next() => {
                let at = a
                    .cursor_position()
                    .map(|(x, y)| Point::new(x.round() as i32, y.round() as i32))
                    .unwrap_or_default();
                let side = match a.barrier_id() {
                    Some(ActivatedBarrier::Barrier(id)) => barrier_sides.get(&id.get()).copied(),
                    _ => None,
                }
                .or_else(|| nearest_side(desk, at, &sides));
                activation = a.activation_id();
                chord.reset();
                match side {
                    Some(side) => emit(CaptureEvent::Entered { side, at }),
                    None => {
                        // Nothing to route to: give input straight back.
                        if let Some(id) = activation.take() {
                            let _ = portal
                                .release(&session, ReleaseOptions::default().set_activation_id(id))
                                .await;
                        }
                    }
                }
            }
            Some(d) = deactivated.next() => {
                if activation.is_some() && d.activation_id() == activation {
                    activation = None;
                    emit(CaptureEvent::Lost);
                }
            }
            Some(_) = disabled.next() => {
                tracing::warn!("compositor disabled input capture");
                enabled = false;
                if activation.take().is_some() {
                    emit(CaptureEvent::Lost);
                }
                apply_barriers!();
            }
            Some(z) = zones_changed.next() => {
                tracing::info!(zone_set = ?z.zone_set(), "screen zones changed");
                if let Ok(Ok(new)) = portal
                    .zones(&session, Default::default())
                    .await
                    .map(|r| r.response())
                {
                    zones = new;
                    if let Some(d) = bounding_box(zones.regions()) {
                        desk = d;
                        let _ = desk_tx.send(d);
                    }
                    apply_barriers!();
                }
            }
            ev = ei_events.next() => {
                let Some(ev) = ev else {
                    tracing::error!("EI connection closed");
                    emit(CaptureEvent::Lost);
                    break;
                };
                let ev = match ev {
                    Ok(ev) => ev,
                    Err(e) => {
                        tracing::error!(error = %e, "EI protocol error");
                        emit(CaptureEvent::Lost);
                        break;
                    }
                };
                match ev {
                    EiEvent::SeatAdded(s) => {
                        s.seat.bind_capabilities(
                            DeviceCapability::Pointer
                                | DeviceCapability::PointerAbsolute
                                | DeviceCapability::Keyboard
                                | DeviceCapability::Scroll
                                | DeviceCapability::Button,
                        );
                        let _ = ctx.flush();
                    }
                    _ if activation.is_none() => {}
                    EiEvent::PointerMotion(m) => emit(CaptureEvent::Motion {
                        dx: f64::from(m.dx),
                        dy: f64::from(m.dy),
                    }),
                    EiEvent::Button(b) => {
                        if let Some(button) = button_of(b.button) {
                            emit(CaptureEvent::Button {
                                button,
                                pressed: b.state == ei::button::ButtonState::Press,
                            });
                        }
                    }
                    EiEvent::ScrollDiscrete(s) => emit(CaptureEvent::Wheel {
                        dx: s.discrete_dx,
                        // EI: positive is down. Wire: positive is up.
                        dy: -s.discrete_dy,
                    }),
                    EiEvent::ScrollDelta(s) => {
                        let dx = (s.dx * SCROLL_UNITS_PER_PIXEL).round() as i32;
                        let dy = (-s.dy * SCROLL_UNITS_PER_PIXEL).round() as i32;
                        if dx != 0 || dy != 0 {
                            emit(CaptureEvent::Wheel { dx, dy });
                        }
                    }
                    EiEvent::KeyboardKey(k) => {
                        let pressed = k.state == ei::keyboard::KeyState::Press;
                        if let Some(usage) = u16::try_from(k.key).ok().and_then(keymap::evdev_to_hid) {
                            let usage = HidUsage(usage);
                            if chord.feed(usage, pressed) {
                                emit(CaptureEvent::Emergency);
                            } else {
                                emit(CaptureEvent::Key { usage, pressed });
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    let _ = portal.disable(&session, Default::default()).await;
    let _ = session.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_side_picks_touched_edge() {
        let d = Rect::new(0, 0, 1366, 768);
        assert_eq!(
            nearest_side(d, Point::new(0, 300), &[Side::Left, Side::Right]),
            Some(Side::Left)
        );
        assert_eq!(
            nearest_side(d, Point::new(1365, 300), &[Side::Left, Side::Right]),
            Some(Side::Right)
        );
        assert_eq!(nearest_side(d, Point::new(1365, 300), &[]), None);
    }
}
