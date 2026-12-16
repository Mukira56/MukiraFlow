//! Serves the local control interface (`mf_ipc`) while the agent
//! runs. Each request is answered from a registry read or an engine
//! snapshot; nothing here can block input.

use std::sync::Arc;
use std::time::Duration;

use mf_ipc::{MAX_REQUEST, Request, Response};
use mf_network::{Discovery, Fingerprint, Registry, Trust};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, watch};

use crate::engine::{EngineIn, EngineStatus};
use crate::net::Ctx;

#[derive(Debug, Clone)]
pub struct Shared {
    pub ctx: Arc<Ctx>,
    pub engine: mpsc::Sender<EngineIn>,
    pub disc: Option<Arc<Discovery>>,
    pub ep: mf_network::Endpoint,
    pub pair: Arc<crate::pairdesk::PairDesk>,
    pub quit: watch::Sender<bool>,
    pub transfers: Arc<crate::transfers::Board>,
}

/// Listen on `endpoint` until `stop` flips.
pub async fn serve(shared: Shared, endpoint: String, mut stop: watch::Receiver<bool>) {
    #[cfg(unix)]
    {
        let listener = match bind_unix(&endpoint) {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(%endpoint, "control socket unavailable (the app cannot talk to the agent): {e}");
                return;
            }
        };
        tracing::info!(%endpoint, "control socket ready");
        loop {
            tokio::select! {
                _ = stop.changed() => break,
                r = listener.accept() => match r {
                    Ok((stream, _)) => {
                        tokio::spawn(handle(shared.clone(), stream));
                    }
                    Err(e) => {
                        tracing::warn!("control socket accept failed: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                },
            }
        }
        let _ = std::fs::remove_file(&endpoint);
    }
    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::ServerOptions;
        let make = |first: bool| {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create(&endpoint)
        };
        let mut server = match make(true) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(%endpoint, "control pipe unavailable (is another agent running?): {e}");
                return;
            }
        };
        tracing::info!(%endpoint, "control pipe ready");
        loop {
            tokio::select! {
                _ = stop.changed() => break,
                r = server.connect() => {
                    if let Err(e) = r {
                        tracing::warn!("control pipe connect failed: {e}");
                        continue;
                    }
                    let next = match make(false) {
                        Ok(s) => s,
                        Err(e) => {
                            tracing::error!("control pipe: {e}");
                            break;
                        }
                    };
                    let conn = std::mem::replace(&mut server, next);
                    tokio::spawn(handle(shared.clone(), conn));
                }
            }
        }
    }
}

#[cfg(unix)]
fn bind_unix(endpoint: &str) -> std::io::Result<tokio::net::UnixListener> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let path = std::path::Path::new(endpoint);
    if let Some(dir) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let meta = std::fs::metadata(dir)?;
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        if meta.uid() != uid || meta.permissions().mode() & 0o077 != 0 {
            return Err(std::io::Error::other(format!(
                "{} must be owned by this user and private (0700)",
                dir.display()
            )));
        }
    }
    // A live agent answers on the socket; a stale file from a crash does not.
    if std::os::unix::net::UnixStream::connect(path).is_ok() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrInUse,
            "another agent is already running",
        ));
    }
    let _ = std::fs::remove_file(path);
    tokio::net::UnixListener::bind(path)
}

async fn handle<S: AsyncRead + AsyncWrite + Unpin>(shared: Shared, stream: S) {
    let (r, mut w) = tokio::io::split(stream);
    let mut reader = BufReader::new(r).take(MAX_REQUEST as u64 + 1);
    let mut line = String::new();
    let read = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line)).await;
    let resp = match read {
        Ok(Ok(_)) if line.len() > MAX_REQUEST => Response::err("request too long"),
        Ok(Ok(_)) => match serde_json::from_str::<Request>(line.trim_end()) {
            Ok(req) => answer(&shared, req).await,
            Err(e) => Response::err(format!("bad request: {e}")),
        },
        _ => return,
    };
    if let Ok(mut out) = serde_json::to_string(&resp) {
        out.push('\n');
        let _ = w.write_all(out.as_bytes()).await;
        let _ = w.shutdown().await;
    }
}

async fn engine_status(shared: &Shared) -> Option<EngineStatus> {
    let (tx, rx) = oneshot::channel();
    shared.engine.send(EngineIn::Status(tx)).await.ok()?;
    tokio::time::timeout(Duration::from_secs(1), rx)
        .await
        .ok()?
        .ok()
}

fn registry(ctx: &Ctx) -> Result<Registry, String> {
    Registry::load(&ctx.registry_path()).map_err(|e| e.to_string())
}

/// The single registry device matching a fingerprint (or unique prefix).
fn find(reg: &Registry, fp: &str) -> Result<Fingerprint, String> {
    let want = fp.to_lowercase().replace('-', "");
    let hits: Vec<Fingerprint> = reg
        .devices
        .iter()
        .map(|d| d.fingerprint)
        .filter(|f| !want.is_empty() && f.to_hex().starts_with(&want))
        .collect();
    match hits.as_slice() {
        [one] => Ok(*one),
        [] => Err(format!("no device matches {fp}")),
        _ => Err(format!("{fp} matches more than one device")),
    }
}

async fn answer(shared: &Shared, req: Request) -> Response {
    let ctx = &shared.ctx;
    match req {
        Request::Status => {
            let engine = engine_status(shared).await;
            Response::ok(json!({
                "version": env!("CARGO_PKG_VERSION"),
                "device": ctx.device_name,
                "fingerprint": ctx.identity.fingerprint().to_hex(),
                "discovery": shared.disc.is_some(),
                "engine": engine,
                "pairing": shared.pair.state(),
                "transfers": shared.transfers.snapshot(),
            }))
        }
        Request::Devices => {
            let reg = match registry(ctx) {
                Ok(r) => r,
                Err(e) => return Response::err(e),
            };
            let online: Vec<String> = engine_status(shared)
                .await
                .map(|s| s.peers.into_iter().map(|p| p.fingerprint).collect())
                .unwrap_or_default();
            let lan = shared.disc.as_ref().map(|d| d.seen()).unwrap_or_default();
            let mut list: Vec<serde_json::Value> = reg
                .devices
                .iter()
                .map(|d| {
                    let hex = d.fingerprint.to_hex();
                    json!({
                        "fingerprint": hex,
                        "short": d.fingerprint.short(),
                        "name": d.name,
                        "trust": match reg.trust(d.fingerprint) {
                            Trust::Paired => "paired",
                            Trust::Revoked => "revoked",
                            Trust::Unknown => "unknown",
                        },
                        "side": d.side,
                        "addr": d.addr,
                        "online": online.contains(&hex),
                        "lan_addr": lan.iter().find(|f| f.fingerprint == d.fingerprint).map(|f| f.addr.to_string()),
                    })
                })
                .collect();
            // Devices announced on the LAN that we have never paired with.
            for f in lan {
                if reg.devices.iter().all(|d| d.fingerprint != f.fingerprint) {
                    list.push(json!({
                        "fingerprint": f.fingerprint.to_hex(),
                        "short": f.fingerprint.short(),
                        "name": f.name,
                        "trust": "unknown",
                        "side": null,
                        "addr": null,
                        "online": false,
                        "lan_addr": f.addr.to_string(),
                    }));
                }
            }
            Response::ok(serde_json::Value::Array(list))
        }
        Request::Layout { fingerprint, side } => {
            let path = ctx.registry_path();
            let mut reg = match registry(ctx) {
                Ok(r) => r,
                Err(e) => return Response::err(e),
            };
            let fp = match find(&reg, &fingerprint) {
                Ok(f) => f,
                Err(e) => return Response::err(e),
            };
            if reg.trust(fp) != Trust::Paired {
                return Response::err("only paired devices can be placed");
            }
            reg.set_side(fp, side);
            match reg.save(&path) {
                Ok(()) => {
                    let id = crate::peers::peer_id(fp);
                    let _ = shared.engine.send(EngineIn::PeerSide { id, side }).await;
                    Response::ok(json!({ "fingerprint": fp.to_hex(), "side": side }))
                }
                Err(e) => Response::err(e.to_string()),
            }
        }
        Request::Revoke { fingerprint } => {
            let path = ctx.registry_path();
            let mut reg = match registry(ctx) {
                Ok(r) => r,
                Err(e) => return Response::err(e),
            };
            let fp = match find(&reg, &fingerprint) {
                Ok(f) => f,
                Err(e) => return Response::err(e),
            };
            reg.revoke(fp);
            match reg.save(&path) {
                Ok(()) => Response::ok(json!({ "fingerprint": fp.to_hex() })),
                Err(e) => Response::err(e.to_string()),
            }
        }
        Request::SendFile { device, path } => {
            let path = std::path::PathBuf::from(path);
            if !path.is_absolute() {
                return Response::err("give the file's full path");
            }
            let meta = match std::fs::metadata(&path) {
                Ok(m) if m.is_file() => m,
                Ok(_) => return Response::err(format!("{} is not a file", path.display())),
                Err(e) => return Response::err(format!("{}: {e}", path.display())),
            };
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
                return Response::err("the file name is not valid UTF-8");
            };
            let (tx, rx) = oneshot::channel();
            if shared
                .engine
                .send(EngineIn::FindPeer {
                    who: device,
                    reply: tx,
                })
                .await
                .is_err()
            {
                return Response::err("input engine not running");
            }
            let (peer, link) = match rx.await {
                Ok(Ok(found)) => found,
                Ok(Err(e)) => return Response::err(e),
                Err(_) => return Response::err("input engine not running"),
            };
            tracing::info!(to = %peer, %name, size = meta.len(), "sending file");
            let t0 = std::time::Instant::now();
            let (id, done) =
                shared
                    .transfers
                    .start(crate::transfers::Direction::Out, &name, &peer, meta.len());
            let stop = shared.transfers.cancel_flag(id);
            match link.send_file_progress(&path, &name, &done, &stop).await {
                Ok(n) => {
                    let secs = t0.elapsed().as_secs_f64();
                    tracing::info!(to = %peer, %name, bytes = n, secs, "file sent");
                    shared.transfers.finish(id, Ok(String::new()));
                    Response::ok(json!({ "to": peer, "name": name, "bytes": n, "secs": secs }))
                }
                Err(e) => {
                    shared.transfers.finish(id, Err(e.to_string()));
                    Response::err(format!("{name} not sent: {e}"))
                }
            }
        }
        Request::PairListen { open } => {
            shared.pair.set_listening(open);
            Response::ok(shared.pair.state())
        }
        Request::PairWith { target } => {
            if target.trim().is_empty() {
                return Response::err("say which device to pair with");
            }
            match shared.pair.start_outgoing(
                ctx.clone(),
                shared.ep.clone(),
                shared.disc.clone(),
                target.trim().to_owned(),
            ) {
                Ok(()) => Response::ok(shared.pair.state()),
                Err(e) => Response::err(e),
            }
        }
        Request::PairDecide { accept } => match shared.pair.decide(accept) {
            Ok(()) => Response::ok(shared.pair.state()),
            Err(e) => Response::err(e),
        },
        Request::PairState => Response::ok(shared.pair.state()),
        Request::CancelTransfer { id } => {
            if shared.transfers.cancel(id) {
                Response::ok(serde_json::Value::Null)
            } else {
                Response::err("that transfer is not in progress")
            }
        }
        Request::Stats => {
            let (tx, rx) = oneshot::channel();
            if shared.engine.send(EngineIn::Stats(tx)).await.is_err() {
                return Response::err("the input engine is not running");
            }
            match tokio::time::timeout(Duration::from_secs(1), rx).await {
                Ok(Ok(s)) => Response::ok(json!(s)),
                _ => Response::err("the input engine did not answer"),
            }
        }
        Request::Quit => {
            tracing::info!("asked to quit over the control interface");
            let _ = shared.quit.send(true);
            Response::ok(serde_json::Value::Null)
        }
        Request::Emergency => match shared.engine.send(EngineIn::Emergency).await {
            Ok(()) => Response::ok(serde_json::Value::Null),
            Err(_) => Response::err("input engine not running"),
        },
    }
}
