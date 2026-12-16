//! Local control interface between a running agent and the CLI / desktop
//! app: one JSON request line, one JSON response line, then the connection
//! closes. A crate of its own so the desktop app links no network or
//! crypto code; the agent (server) and the app (client) share it.
//!
//! * Linux: Unix socket `$XDG_RUNTIME_DIR/mukiraflow/agent.sock`. The
//!   runtime directory belongs to the user (0700) and the socket's own
//!   directory is created 0700, so only this user can connect.
//! * Windows: named pipe `\\.\pipe\mukiraflow-agent-<user>`, local clients
//!   only. The default pipe DACL lets only the owner, SYSTEM and
//!   administrators write, and a request needs write access.
//!
//! The input path never waits on IPC: the agent answers from snapshots.

use std::io::{BufRead, BufReader, Write};
#[cfg(not(windows))]
use std::path::PathBuf;
use std::time::Duration;

use mf_protocol::Side;
use serde::{Deserialize, Serialize};

/// Longest request line the agent reads.
pub const MAX_REQUEST: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Request {
    /// Agent and engine state.
    Status,
    /// Paired/revoked devices, with online and LAN state.
    Devices,
    /// Place (or unplace) a paired device's screen.
    Layout {
        fingerprint: String,
        side: Option<Side>,
    },
    /// Stop trusting a device.
    Revoke {
        fingerprint: String,
    },
    /// Release everything and take local control back.
    Emergency,
    /// Send a file (absolute path on this computer) to a connected device,
    /// by name or fingerprint prefix. Answers when the file has arrived.
    SendFile {
        device: String,
        path: String,
    },
    PairListen {
        open: bool,
    },
    PairWith {
        target: String,
    },
    PairDecide {
        accept: bool,
    },
    PairState,
    Quit,
    Stats,
    CancelTransfer {
        id: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub data: serde_json::Value,
}

impl Response {
    pub fn ok(data: serde_json::Value) -> Self {
        Self {
            ok: true,
            error: None,
            data,
        }
    }

    pub fn err(e: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(e.into()),
            data: serde_json::Value::Null,
        }
    }
}

/// Where the agent listens. `MUKIRAFLOW_IPC` overrides it (tests, several
/// agents on one machine).
pub fn endpoint() -> String {
    if let Some(p) = std::env::var_os("MUKIRAFLOW_IPC") {
        return p.to_string_lossy().into_owned();
    }
    #[cfg(windows)]
    {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
        let user: String = user
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        format!(r"\\.\pipe\mukiraflow-agent-{user}")
    }
    #[cfg(not(windows))]
    {
        let base = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(
            // No runtime dir (e.g. a bare SSH login): a per-user directory
            // under /tmp, which the agent creates 0700 and checks.
            || {
                // SAFETY: getuid has no preconditions and cannot fail.
                let uid = unsafe { libc::getuid() };
                std::env::temp_dir().join(format!("mukiraflow-{uid}"))
            },
            |d| PathBuf::from(d).join("mukiraflow"),
        );
        base.join("agent.sock").to_string_lossy().into_owned()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("the agent is not running (no control socket at {0})")]
    NotRunning(String),
    #[error("control socket: {0}")]
    Io(#[from] std::io::Error),
    #[error("bad response from the agent: {0}")]
    Bad(String),
    #[error("{0}")]
    Agent(String),
}

/// Send one request to the running agent and return its `data`.
pub fn request(req: &Request) -> Result<serde_json::Value, IpcError> {
    request_at(&endpoint(), req)
}

pub fn request_at(endpoint: &str, req: &Request) -> Result<serde_json::Value, IpcError> {
    let mut line = serde_json::to_string(req).map_err(|e| IpcError::Bad(e.to_string()))?;
    line.push('\n');
    // A file transfer answers when it is done; everything else within 5 s.
    let timeout = match req {
        Request::SendFile { .. } => None,
        _ => Some(Duration::from_secs(5)),
    };
    let reply = exchange(endpoint, line.as_bytes(), timeout)?;
    let resp: Response =
        serde_json::from_str(reply.trim_end()).map_err(|e| IpcError::Bad(e.to_string()))?;
    if resp.ok {
        Ok(resp.data)
    } else {
        Err(IpcError::Agent(
            resp.error.unwrap_or_else(|| "request failed".into()),
        ))
    }
}

#[cfg(unix)]
fn exchange(endpoint: &str, line: &[u8], timeout: Option<Duration>) -> Result<String, IpcError> {
    use std::os::unix::net::UnixStream;
    let mut s = UnixStream::connect(endpoint).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
            IpcError::NotRunning(endpoint.to_owned())
        }
        _ => IpcError::Io(e),
    })?;
    s.set_read_timeout(timeout)?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    s.write_all(line)?;
    let mut out = String::new();
    BufReader::new(s).read_line(&mut out)?;
    Ok(out)
}

#[cfg(windows)]
fn exchange(endpoint: &str, line: &[u8], _timeout: Option<Duration>) -> Result<String, IpcError> {
    // A named pipe opens like a file. Busy instances are retried briefly.
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let mut f = loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(endpoint)
        {
            Ok(f) => break f,
            Err(e) if e.raw_os_error() == Some(231) && std::time::Instant::now() < deadline => {
                // ERROR_PIPE_BUSY
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(IpcError::NotRunning(endpoint.to_owned()));
            }
            Err(e) => return Err(IpcError::Io(e)),
        }
    };
    f.write_all(line)?;
    let mut out = String::new();
    BufReader::new(f).read_line(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_json_shape() {
        let r = Request::Layout {
            fingerprint: "ab".into(),
            side: Some(Side::Right),
        };
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            r#"{"cmd":"layout","fingerprint":"ab","side":"right"}"#
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"status"}"#).unwrap(),
            Request::Status
        );
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"format-disk"}"#).is_err());
    }
}
