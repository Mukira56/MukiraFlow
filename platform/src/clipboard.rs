//! System clipboard (text) on a dedicated thread.
//!
//! On X11 and Wayland the process that set the clipboard must stay alive
//! and keep its clipboard handle to serve pastes, and on Windows clipboard
//! calls must not overlap. So one thread owns the only handle and every
//! request goes through it. Calls never block the caller's async runtime
//! for longer than a channel round trip.
//!
//! Wayland: arboard uses the wlr data-control protocol (KWin and wlroots
//! compositors support it), so no window or focus is needed.

use std::sync::mpsc;
use std::time::Duration;

/// Largest text we read or write (8 MiB). Bigger clipboards are skipped.
pub const MAX_TEXT: usize = 8 << 20;

enum Op {
    Get(mpsc::Sender<Option<String>>),
    Set(String, mpsc::Sender<Result<(), String>>),
}

/// Handle to the clipboard thread. Cheap to clone.
#[derive(Clone)]
pub struct Clipboard {
    tx: mpsc::Sender<Op>,
}

impl std::fmt::Debug for Clipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Clipboard")
    }
}

impl Clipboard {
    /// Open the system clipboard. Fails without a graphical session.
    pub fn open() -> Result<Self, String> {
        let (tx, rx) = mpsc::channel::<Op>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        std::thread::Builder::new()
            .name("mf-clipboard".into())
            .spawn(move || {
                let mut cb = match arboard::Clipboard::new() {
                    Ok(c) => {
                        let _ = ready_tx.send(Ok(()));
                        c
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.to_string()));
                        return;
                    }
                };
                // Ends when every handle is dropped.
                while let Ok(op) = rx.recv() {
                    match op {
                        Op::Get(reply) => {
                            let text = cb.get_text().ok().filter(|t| t.len() <= MAX_TEXT);
                            let _ = reply.send(text);
                        }
                        Op::Set(text, reply) => {
                            let _ = reply.send(cb.set_text(text).map_err(|e| e.to_string()));
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        ready_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "clipboard did not start".to_owned())??;
        Ok(Self { tx })
    }

    /// Current text, if the clipboard holds text no larger than [`MAX_TEXT`].
    /// Blocking: call from a blocking context.
    pub fn get_text(&self) -> Option<String> {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Op::Get(tx)).ok()?;
        rx.recv_timeout(Duration::from_secs(2)).ok().flatten()
    }

    /// Replace the clipboard with `text`. Blocking.
    pub fn set_text(&self, text: String) -> Result<(), String> {
        if text.len() > MAX_TEXT {
            return Err("text too large for the clipboard".into());
        }
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Op::Set(text, tx))
            .map_err(|_| "clipboard thread stopped".to_owned())?;
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(|_| "clipboard did not answer".to_owned())?
    }
}
