//! Clipboard sharing, at handoff only.
//!
//! * When this machine hands control to a peer (grant accepted), the peer
//!   receives our clipboard, so what was copied here pastes there.
//! * When a controlling peer takes control back (revoke), it receives our
//!   clipboard, so what was copied here while controlled pastes there.
//!
//! Nothing is sent while nobody moves between machines, and an item is not
//! sent again if it is what we last sent or received. Items travel on their
//! own low-priority QUIC stream; clipboard work runs on blocking threads
//! and never delays the input engine.

use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use mf_network::Link;
use mf_platform::clipboard::Clipboard;

#[derive(Debug, Clone)]
pub struct ClipSync {
    cb: Clipboard,
    /// Hash of the text last sent or received.
    last: Arc<Mutex<Option<u64>>>,
}

fn digest(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

impl ClipSync {
    pub fn open() -> Option<Self> {
        match Clipboard::open() {
            Ok(cb) => Some(Self {
                cb,
                last: Arc::default(),
            }),
            Err(e) => {
                tracing::warn!("clipboard sharing unavailable: {e}");
                None
            }
        }
    }

    /// Send our clipboard to `peer` over `link` if it changed.
    pub fn push(&self, link: Link, peer: String) {
        let this = self.clone();
        tokio::spawn(async move {
            let cb = this.cb.clone();
            let Ok(Some(text)) = tokio::task::spawn_blocking(move || cb.get_text()).await else {
                return;
            };
            if text.is_empty() {
                return;
            }
            let d = digest(&text);
            if this.last.lock().ok().and_then(|l| *l) == Some(d) {
                return;
            }
            match link.send_clipboard_text(&text).await {
                Ok(()) => {
                    if let Ok(mut l) = this.last.lock() {
                        *l = Some(d);
                    }
                    tracing::debug!(%peer, bytes = text.len(), "clipboard sent");
                }
                Err(e) => tracing::warn!(%peer, "clipboard not sent: {e}"),
            }
        });
    }

    /// Put text received from `peer` on our clipboard.
    pub fn received(&self, text: String, peer: String) {
        if let Ok(mut l) = self.last.lock() {
            *l = Some(digest(&text));
        }
        let cb = self.cb.clone();
        tokio::task::spawn_blocking(move || {
            let n = text.len();
            match cb.set_text(text) {
                Ok(()) => tracing::debug!(%peer, bytes = n, "clipboard received"),
                Err(e) => tracing::warn!(%peer, "could not set the clipboard: {e}"),
            }
        });
    }
}
