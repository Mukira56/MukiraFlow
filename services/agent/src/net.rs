//! Networking commands: identity, pairing, device management, ping, and the
//! listener used by `run`.

use std::net::{Ipv4Addr, SocketAddr};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use mf_config::Paths;
use mf_network::registry::REGISTRY_FILE;
use mf_network::sas::format_code;
use mf_network::transport::DEFAULT_PORT;
use mf_network::{Endpoint, Identity, Mode, PairOutcome, PairingCandidate, Registry};
use mf_protocol::message::{ControlMessage, MAX_DEVICE_NAME_LEN};

/// Everything a networking command needs.
pub struct Ctx {
    pub paths: Paths,
    pub identity: Identity,
    pub device_name: String,
}

impl Ctx {
    pub fn load(paths: Paths, configured_name: &str) -> Result<Self, String> {
        let identity = Identity::load_or_create(&paths.data_dir).map_err(|e| e.to_string())?;
        Ok(Self {
            device_name: device_name(configured_name),
            paths,
            identity,
        })
    }

    fn registry_path(&self) -> std::path::PathBuf {
        self.paths.data_dir.join(REGISTRY_FILE)
    }

    fn registry(&self) -> Result<Registry, String> {
        Registry::load(&self.registry_path()).map_err(|e| e.to_string())
    }
}

/// The configured name, else the hostname, made valid for `Hello`.
pub fn device_name(configured: &str) -> String {
    let raw = if configured.is_empty() {
        mf_platform::hostname().unwrap_or_default()
    } else {
        configured.to_owned()
    };
    let mut name: String = raw.chars().filter(|c| !c.is_control()).collect();
    while name.len() > MAX_DEVICE_NAME_LEN {
        name.pop();
    }
    if name.is_empty() {
        name = "unnamed".into();
    }
    name
}

/// Parse `host`, `host:port`, `[v6]:port` or `v6`, resolving names.
async fn resolve(target: &str) -> Result<SocketAddr, String> {
    let with_port = if target.parse::<std::net::IpAddr>().is_ok() {
        // Bare IPv4/IPv6 literal.
        SocketAddr::new(target.parse().map_err(|_| "bad address")?, DEFAULT_PORT).to_string()
    } else if target
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
    {
        target.to_owned()
    } else {
        format!("{target}:{DEFAULT_PORT}")
    };
    tokio::net::lookup_host(&with_port)
        .await
        .map_err(|e| format!("cannot resolve {target}: {e}"))?
        .find(SocketAddr::is_ipv4)
        .ok_or_else(|| format!("{target} has no IPv4 address"))
}

fn bind(ctx: &Ctx, port: u16) -> Result<Endpoint, String> {
    let addr = SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), port);
    Endpoint::bind(&ctx.identity, addr).map_err(|e| format!("cannot bind UDP {addr}: {e}"))
}

pub fn identity(ctx: &Ctx) -> ExitCode {
    println!("device name  {}", ctx.device_name);
    println!("fingerprint  {}", ctx.identity.fingerprint());
    println!("full         {}", ctx.identity.fingerprint().to_hex());
    ExitCode::SUCCESS
}

pub fn devices(ctx: &Ctx) -> ExitCode {
    let reg = match ctx.registry() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    if reg.devices.is_empty() {
        println!("no paired devices (pair with `mukiraflow-agent pair`)");
    }
    for d in &reg.devices {
        println!(
            "{}  {:<8}  {}",
            d.fingerprint,
            if d.revoked { "revoked" } else { "paired" },
            d.name
        );
    }
    ExitCode::SUCCESS
}

pub fn revoke(ctx: &Ctx, prefix: &str) -> ExitCode {
    let path = ctx.registry_path();
    let mut reg = match ctx.registry() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let matches: Vec<_> = reg
        .find_by_prefix(prefix)
        .iter()
        .map(|d| (d.fingerprint, d.name.clone()))
        .collect();
    match matches.as_slice() {
        [(fp, name)] => {
            reg.revoke(*fp);
            if let Err(e) = reg.save(&path) {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
            println!("revoked {fp} ({name}); a running agent refuses it from its next connection");
            ExitCode::SUCCESS
        }
        [] => {
            eprintln!("no paired device matches `{prefix}`");
            ExitCode::FAILURE
        }
        _ => {
            eprintln!("`{prefix}` matches several devices; give more of the fingerprint");
            ExitCode::FAILURE
        }
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
}

/// `pair --listen [port]` or `pair <host[:port]>`.
pub fn pair(ctx: &Ctx, listen: Option<u16>, target: Option<&str>) -> ExitCode {
    let result = runtime().and_then(|rt| rt.block_on(pair_async(ctx, listen, target)));
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn pair_async(
    ctx: &Ctx,
    listen: Option<u16>,
    target: Option<&str>,
) -> Result<ExitCode, String> {
    let reg = ctx.registry()?;
    println!(
        "this device: {} ({})",
        ctx.device_name,
        ctx.identity.fingerprint()
    );
    let (ep, session) = if let Some(port) = listen {
        let ep = bind(ctx, port)?;
        println!(
            "waiting for a pairing request on UDP port {} (Ctrl-C to cancel)…",
            ep.local_addr().map_err(|e| e.to_string())?.port()
        );
        loop {
            let Some(inc) = ep.accept().await else {
                return Err("endpoint closed".into());
            };
            match Endpoint::complete(inc, Mode::Pairing, &ctx.device_name, &reg).await {
                Ok(s) => break (ep, s),
                Err(e) => eprintln!("ignored a connection attempt: {e}"),
            }
        }
    } else {
        let target = target.ok_or("missing target")?;
        let addr = resolve(target).await?;
        let ep = bind(ctx, 0)?;
        println!("connecting to {addr}…");
        let s = ep
            .connect(addr, Mode::Pairing, &ctx.device_name, &reg)
            .await
            .map_err(|e| format!("{e} (is `mukiraflow-agent pair --listen` running there?)"))?;
        (ep, s)
    };

    let cand =
        PairingCandidate::new(session, ctx.identity.fingerprint()).map_err(|e| e.to_string())?;
    println!();
    println!(
        "  peer         {} ({})",
        cand.peer_name(),
        cand.peer_fingerprint()
    );
    println!("  pairing code {}", format_code(cand.code()));
    println!();
    println!("Check that the other device shows the SAME code.");
    let accept = confirm("Do the codes match? [y/N] ").await;
    if accept {
        println!("waiting for the other device to confirm…");
    }
    let outcome = cand.finish(accept).await.map_err(|e| e.to_string())?;
    ep.wait_idle().await;
    match outcome {
        PairOutcome::Paired { fingerprint, name } => {
            let mut reg = ctx.registry()?;
            reg.add_paired(fingerprint, &name);
            reg.save(&ctx.registry_path()).map_err(|e| e.to_string())?;
            println!("paired with {name} ({fingerprint})");
            Ok(ExitCode::SUCCESS)
        }
        PairOutcome::RejectedLocally => {
            println!("pairing cancelled; nothing was saved");
            Ok(ExitCode::FAILURE)
        }
        PairOutcome::RejectedByPeer => {
            println!("the other device rejected the pairing; nothing was saved");
            Ok(ExitCode::FAILURE)
        }
    }
}

async fn confirm(prompt: &str) -> bool {
    use std::io::Write;
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).is_ok()
            && matches!(line.trim(), "y" | "Y" | "yes" | "YES" | "Yes")
    })
    .await
    .unwrap_or(false)
}

/// `ping <host[:port]> [count]`: authenticated control-channel round trips.
pub fn ping(ctx: &Ctx, target: &str, count: u32) -> ExitCode {
    let result = runtime().and_then(|rt| rt.block_on(ping_async(ctx, target, count)));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn ping_async(ctx: &Ctx, target: &str, count: u32) -> Result<(), String> {
    let reg = ctx.registry()?;
    let addr = resolve(target).await?;
    let ep = bind(ctx, 0)?;
    let t0 = Instant::now();
    let mut s = ep
        .connect(addr, Mode::Normal, &ctx.device_name, &reg)
        .await
        .map_err(|e| e.to_string())?;
    println!(
        "connected to {} ({}) at {addr}, protocol {}, handshake {:.1} ms",
        s.peer.name,
        s.peer.fingerprint,
        s.peer.version,
        t0.elapsed().as_secs_f64() * 1e3
    );
    let clock = Instant::now();
    let mut rtts = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let sent = clock.elapsed().as_micros() as u64;
        s.control
            .send(&ControlMessage::Heartbeat { sent_micros: sent })
            .await
            .map_err(|e| e.to_string())?;
        let reply = tokio::time::timeout(Duration::from_secs(2), s.control.recv()).await;
        match reply {
            Ok(Ok(Some(ControlMessage::HeartbeatAck { echoed_micros })))
                if echoed_micros == sent =>
            {
                let rtt = clock.elapsed().as_micros() as u64 - sent;
                println!("  rtt {:.2} ms", rtt as f64 / 1e3);
                rtts.push(rtt);
            }
            Ok(Ok(other)) => return Err(format!("unexpected reply {other:?}")),
            Ok(Err(e)) => return Err(e.to_string()),
            Err(_) => println!("  timeout"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    s.close().await;
    ep.wait_idle().await;
    if rtts.is_empty() {
        return Err("no replies".into());
    }
    rtts.sort_unstable();
    let ms = |us: u64| us as f64 / 1e3;
    let avg = rtts.iter().sum::<u64>() / rtts.len() as u64;
    let p99 = rtts[(rtts.len() * 99 / 100).min(rtts.len() - 1)];
    println!(
        "{} / {count} replies; min {:.2} / avg {:.2} / p99 {:.2} / max {:.2} ms",
        rtts.len(),
        ms(rtts[0]),
        ms(avg),
        ms(p99),
        ms(*rtts.last().unwrap_or(&0))
    );
    Ok(())
}

/// Accept paired peers until `shutdown` resolves. Answers heartbeats on the
/// control channel. (Input injection arrives in Milestone 3.)
pub async fn listen(
    ctx: &Ctx,
    port: u16,
    shutdown: impl Future<Output = ()>,
) -> Result<(), String> {
    let ep = bind(ctx, port)?;
    tracing::info!(
        addr = %ep.local_addr().map_err(|e| e.to_string())?,
        fingerprint = %ctx.identity.fingerprint(),
        "listening for paired devices"
    );
    let mut shutdown = std::pin::pin!(shutdown);
    loop {
        let inc = tokio::select! {
            () = &mut shutdown => break,
            inc = ep.accept() => match inc { Some(i) => i, None => break },
        };
        // Reload per connection so `pair`/`revoke` take effect without a restart.
        let reg = match ctx.registry() {
            Ok(r) => r,
            Err(e) => {
                tracing::error!("device registry unreadable, refusing connection: {e}");
                inc.refuse();
                continue;
            }
        };
        let name = ctx.device_name.clone();
        tokio::spawn(async move {
            let remote = inc.remote_address();
            let mut s = match Endpoint::complete(inc, Mode::Normal, &name, &reg).await {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!(%remote, "connection failed: {e}");
                    return;
                }
            };
            tracing::info!(%remote, peer = %s.peer.name, fingerprint = %s.peer.fingerprint,
                version = %s.peer.version, "peer connected");
            loop {
                match s.control.recv().await {
                    Ok(Some(ControlMessage::Heartbeat { sent_micros })) => {
                        let ack = ControlMessage::HeartbeatAck {
                            echoed_micros: sent_micros,
                        };
                        if s.control.send(&ack).await.is_err() {
                            break;
                        }
                    }
                    Ok(Some(ControlMessage::Goodbye) | None) => break,
                    Ok(Some(other)) => {
                        tracing::debug!(?other, "control message not handled before Milestone 3");
                    }
                    Err(e) => {
                        tracing::warn!(peer = %s.peer.name, "control stream error: {e}");
                        break;
                    }
                }
            }
            tracing::info!(peer = %s.peer.name, "peer disconnected");
        });
    }
    ep.close();
    ep.wait_idle().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_name_is_always_valid() {
        assert_eq!(device_name("desk"), "desk");
        assert_eq!(device_name("a\u{7}b"), "ab");
        assert_eq!(device_name(&"é".repeat(40)).len(), 64);
        let n = device_name("");
        assert!(!n.is_empty() && n.len() <= MAX_DEVICE_NAME_LEN);
    }

    #[tokio::test]
    async fn resolve_forms() {
        assert_eq!(
            resolve("127.0.0.1").await.unwrap(),
            "127.0.0.1:47800".parse().unwrap()
        );
        assert_eq!(
            resolve("127.0.0.1:9").await.unwrap(),
            "127.0.0.1:9".parse().unwrap()
        );
        assert_eq!(resolve("localhost:5").await.unwrap().port(), 5);
    }
}
