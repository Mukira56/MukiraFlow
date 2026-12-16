//! File transfer: one bidirectional stream per file
//! ([`crate::transport::StreamKind::File`]).
//!
//! Sender → receiver, after the kind byte: `size: u64 LE`, `name_len: u16
//! LE`, `name: UTF-8`, then exactly `size` bytes, then FIN.
//! Receiver → sender, once the file is stored or rejected: a status byte
//! ([`answer`]) and, for failures, a short UTF-8 reason, then FIN. The
//! sender reports success only after this answer.
//!
//! The receiver decides where a file goes. The sender's name is reduced to
//! a safe base name ([`safe_name`]); the file is written under a temporary
//! `.part` name created exclusively, and renamed to a name that does not
//! exist yet only when every byte has arrived. Nothing is ever overwritten,
//! and a transfer that ends early leaves nothing behind.

use std::path::{Path, PathBuf};

use tokio::io::AsyncWriteExt;

use crate::NetError;

/// Longest file name accepted on the wire (bytes).
pub const MAX_NAME: usize = 255;

/// Reduce a sender-supplied name to a safe base name, or `None`.
///
/// Keeps only the last path component (both `/` and `\` separate), removes
/// control characters and characters Windows forbids, trims dots and
/// spaces, rejects reserved Windows device names, and limits the length.
pub fn safe_name(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        .collect();
    let trimmed = cleaned.trim_matches(|c: char| c == '.' || c == ' ');
    if trimmed.is_empty() {
        return None;
    }
    let stem = trimmed.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        return None;
    }
    // Limit to 200 bytes on a character boundary, keeping the extension.
    let mut out = trimmed.to_owned();
    if out.len() > 200 {
        let ext = out
            .rfind('.')
            .filter(|&i| out.len() - i <= 16)
            .map(|i| out[i..].to_owned())
            .unwrap_or_default();
        let mut stem: String = String::new();
        for c in out.chars() {
            if stem.len() + c.len_utf8() + ext.len() > 200 {
                break;
            }
            stem.push(c);
        }
        out = stem + &ext;
    }
    Some(out)
}

/// `dir/name`, or `dir/stem (n).ext` for the first n that does not exist.
fn free_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Status byte of the receiver's answer.
pub mod answer {
    pub const STORED: u8 = 0;
    pub const FAILED: u8 = 1;
    pub const REFUSED: u8 = 2;
}

pub(crate) fn parse_answer(reply: &[u8]) -> Result<(), NetError> {
    let reason = || String::from_utf8_lossy(reply.get(1..).unwrap_or_default()).into_owned();
    match reply.first() {
        Some(&answer::STORED) => Ok(()),
        Some(&answer::REFUSED) => Err(NetError::Peer(format!(
            "the other computer refused the file: {}",
            reason()
        ))),
        Some(&answer::FAILED) => Err(NetError::Peer(format!(
            "the other computer could not store the file: {}",
            reason()
        ))),
        _ => Err(NetError::Protocol(
            "the other computer did not confirm the file".into(),
        )),
    }
}

pub(crate) fn encode_header(name: &str, size: u64) -> Result<Vec<u8>, NetError> {
    if name.is_empty() || name.len() > MAX_NAME {
        return Err(NetError::Protocol("file name empty or too long".into()));
    }
    let mut h = Vec::with_capacity(10 + name.len());
    h.extend_from_slice(&size.to_le_bytes());
    h.extend_from_slice(&(name.len() as u16).to_le_bytes());
    h.extend_from_slice(name.as_bytes());
    Ok(h)
}

/// An incoming file: inspect [`name`](Self::name) and [`size`](Self::size),
/// then [`save_into`](Self::save_into) a directory or drop it to refuse.
#[derive(Debug)]
pub struct FileReceiver {
    pub(crate) recv: quinn::RecvStream,
    pub(crate) reply: quinn::SendStream,
    pub(crate) name: String,
    pub(crate) size: u64,
}

impl FileReceiver {
    pub(crate) async fn read_header(
        mut recv: quinn::RecvStream,
        reply: quinn::SendStream,
    ) -> Result<Self, NetError> {
        let mut fixed = [0u8; 10];
        recv.read_exact(&mut fixed)
            .await
            .map_err(|_| NetError::Protocol("file header ended early".into()))?;
        let size = u64::from_le_bytes([
            fixed[0], fixed[1], fixed[2], fixed[3], fixed[4], fixed[5], fixed[6], fixed[7],
        ]);
        let len = usize::from(u16::from_le_bytes([fixed[8], fixed[9]]));
        if len == 0 || len > MAX_NAME {
            return Err(NetError::Protocol("bad file name length".into()));
        }
        let mut name = vec![0u8; len];
        recv.read_exact(&mut name)
            .await
            .map_err(|_| NetError::Protocol("file header ended early".into()))?;
        let name = String::from_utf8(name)
            .map_err(|_| NetError::Protocol("file name is not UTF-8".into()))?;
        Ok(Self {
            recv,
            reply,
            name,
            size,
        })
    }

    /// Name as the sender gave it (untrusted; never use it as a path).
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    async fn answer(&mut self, status: u8, reason: &str) {
        let mut msg = vec![status];
        msg.extend_from_slice(reason.as_bytes().get(..512).unwrap_or(reason.as_bytes()));
        let _ = self.reply.write_all(&msg).await;
        let _ = self.reply.finish();
        // Let the answer reach the sender before the stream is dropped.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), self.reply.stopped()).await;
    }

    /// Refuse the file, telling the sender why.
    pub async fn refuse(mut self, reason: &str) {
        let _ = self.recv.stop(1u32.into());
        self.answer(answer::REFUSED, reason).await;
    }

    /// Receive into `dir` (created if missing). Returns the final path.
    pub async fn save_into(self, dir: &Path) -> Result<PathBuf, NetError> {
        self.save_into_progress(
            dir,
            &std::sync::atomic::AtomicU64::new(0),
            &std::sync::atomic::AtomicBool::new(false),
        )
        .await
    }

    pub async fn save_into_progress(
        mut self,
        dir: &Path,
        progress: &std::sync::atomic::AtomicU64,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<PathBuf, NetError> {
        let result = self.store(dir, progress, cancel).await;
        match &result {
            Ok(_) => self.answer(answer::STORED, "").await,
            Err(NetError::Cancelled) => {
                let _ = self.recv.stop(1u32.into());
                self.answer(answer::FAILED, "it was cancelled there").await;
            }
            Err(e) => {
                let _ = self.recv.stop(1u32.into());
                self.answer(answer::FAILED, &e.to_string()).await;
            }
        }
        result
    }

    async fn store(
        &mut self,
        dir: &Path,
        progress: &std::sync::atomic::AtomicU64,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<PathBuf, NetError> {
        let Some(name) = safe_name(&self.name) else {
            return Err(NetError::Protocol(format!(
                "unusable file name {:?}",
                self.name
            )));
        };
        tokio::fs::create_dir_all(dir).await?;
        // Exclusive temporary file: never follows or replaces anything.
        let part = free_path(dir, &format!(".{name}.part"));
        let mut f = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
            .await?;
        let result = async {
            let mut got: u64 = 0;
            while let Some(chunk) = self
                .recv
                .read_chunk(256 * 1024, true)
                .await
                .map_err(|e| NetError::Protocol(format!("file stream: {e}")))?
            {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return Err(NetError::Cancelled);
                }
                got += chunk.bytes.len() as u64;
                if got > self.size {
                    return Err(NetError::Protocol("file larger than announced".into()));
                }
                f.write_all(&chunk.bytes).await?;
                progress.store(got, std::sync::atomic::Ordering::Relaxed);
            }
            if got != self.size {
                return Err(NetError::Protocol(format!(
                    "file ended after {got} of {} bytes",
                    self.size
                )));
            }
            f.flush().await?;
            f.sync_all().await?;
            Ok(())
        }
        .await;
        drop(f);
        if let Err(e) = result {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(e);
        }
        let dest = free_path(dir, &name);
        tokio::fs::rename(&part, &dest).await?;
        Ok(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_reduced_to_safe_base_names() {
        assert_eq!(safe_name("report.pdf").as_deref(), Some("report.pdf"));
        assert_eq!(safe_name("../../etc/passwd").as_deref(), Some("passwd"));
        assert_eq!(safe_name(r"C:\Users\x\a.txt").as_deref(), Some("a.txt"));
        assert_eq!(safe_name("a\u{0}b\nc.txt").as_deref(), Some("abc.txt"));
        assert_eq!(safe_name("what?<>.txt").as_deref(), Some("what.txt"));
        assert_eq!(safe_name("  .hidden. ").as_deref(), Some("hidden"));
        assert_eq!(safe_name(".."), None);
        assert_eq!(safe_name("/"), None);
        assert_eq!(safe_name("CON"), None);
        assert_eq!(safe_name("con.txt"), None);
        assert_eq!(safe_name("com1.log"), None);
        assert_eq!(safe_name("COM10.log").as_deref(), Some("COM10.log"));
        assert_eq!(safe_name("café ☕.md").as_deref(), Some("café ☕.md"));
        let long = format!("{}.tar.gz", "é".repeat(300));
        let s = safe_name(&long).unwrap();
        assert!(s.len() <= 200 && s.ends_with(".gz"), "{s}");
    }

    #[test]
    fn existing_files_are_never_reused() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(free_path(dir.path(), "a.txt"), dir.path().join("a.txt"));
        std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
        std::fs::write(dir.path().join("a (1).txt"), b"x").unwrap();
        assert_eq!(free_path(dir.path(), "a.txt"), dir.path().join("a (2).txt"));
        std::fs::write(dir.path().join("Makefile"), b"x").unwrap();
        assert_eq!(
            free_path(dir.path(), "Makefile"),
            dir.path().join("Makefile (1)")
        );
    }

    #[test]
    fn header_rejects_bad_names() {
        assert!(encode_header("", 1).is_err());
        assert!(encode_header(&"x".repeat(MAX_NAME + 1), 1).is_err());
        let h = encode_header("a", 258).unwrap();
        assert_eq!(h, [2, 1, 0, 0, 0, 0, 0, 0, 1, 0, b'a']);
    }
}
