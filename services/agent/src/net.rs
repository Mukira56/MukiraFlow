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
use mf_protocol::Side;
use mf_protocol::message::{ControlMessage, MAX_DEVICE_NAME_LEN};

/// Everything a networking command needs.
#[derive(Debug)]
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

    pub fn registry_path(&self) -> std::path::PathBuf {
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
/// Resolve a target typed by the user: an IP or host name (port optional),
/// or else the name or fingerprint prefix of a device announced on the LAN.
pub(crate) async fn resolve(target: &str) -> Result<SocketAddr, String> {
    // An IP or an explicit port means a network address. A bare word is
    // more likely a MukiraFlow device name, which can differ from (or
    // collide with) a host name, so the LAN is asked first.
    let explicit = target.parse::<std::net::IpAddr>().is_ok()
        || target
            .rsplit_once(':')
            .is_some_and(|(_, p)| p.parse::<u16>().is_ok());
    if !explicit && let Some(a) = find_on_lan(target).await {
        return Ok(a);
    }
    resolve_host(target).await
}

/// Look for `target` (device name, case-insensitive, or fingerprint prefix)
/// among devices announced on the LAN for up to 3 s.
async fn find_on_lan(target: &str) -> Option<SocketAddr> {
    let want = target.to_lowercase().replace('-', "");
    if want.is_empty() {
        return None;
    }
    let disc = mf_network::Discovery::browse_only().ok()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let found = loop {
        let hit = disc.seen().into_iter().find(|d| {
            d.name.to_lowercase() == target.to_lowercase()
                || d.fingerprint.to_hex().starts_with(&want)
        });
        if hit.is_some() || Instant::now() >= deadline {
            break hit;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    disc.shutdown();
    let d = found?;
    println!("found {} on the LAN at {}", d.name, d.addr);
    Some(d.addr)
}

/// `status`: ask the running agent what it is doing.
pub fn status() -> ExitCode {
    use mf_ipc::{Request, request};
    let v = match request(&Request::Status) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let s = |p: &str| {
        v.pointer(p)
            .and_then(|x| x.as_str())
            .unwrap_or("?")
            .to_owned()
    };
    println!("agent      running ({} {})", s("/device"), s("/version"));
    let Some(e) = v.get("engine").filter(|e| !e.is_null()) else {
        println!("engine     not responding");
        return ExitCode::FAILURE;
    };
    let mode = s("/engine/mode");
    match e.get("with").and_then(|w| w.as_str()) {
        Some(w) => println!("mode       {mode} ({w})"),
        None => println!("mode       {mode}"),
    }
    println!(
        "capture    {}   injection {}",
        s("/engine/capture"),
        e.get("injection")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    );
    let peers = e
        .get("peers")
        .and_then(|p| p.as_array())
        .cloned()
        .unwrap_or_default();
    if peers.is_empty() {
        println!("connected  nobody");
    }
    for p in peers {
        let side = p.get("side").and_then(|x| x.as_str()).unwrap_or("unplaced");
        let rtt = p
            .get("rtt_ms")
            .and_then(serde_json::Value::as_f64)
            .map_or_else(|| "-".to_owned(), |r| format!("{r:.1} ms"));
        println!(
            "connected  {:<20} {:<9} rtt {}",
            p.get("name").and_then(|x| x.as_str()).unwrap_or("?"),
            side,
            rtt
        );
    }
    ExitCode::SUCCESS
}

pub fn stats() -> ExitCode {
    use mf_ipc::{Request, request};
    let v = match request(&Request::Stats) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let n = |k: &str| v.get(k).and_then(serde_json::Value::as_u64).unwrap_or(0);
    let ms = |h: &serde_json::Value, k: &str| {
        h.get(k)
            .and_then(serde_json::Value::as_u64)
            .map_or_else(|| "-".to_owned(), |us| format!("{:.2}", us as f64 / 1000.0))
    };
    println!(
        "{:<34} {:>8} {:>8} {:>8} {:>8} {:>8}",
        "milliseconds", "count", "p50", "p95", "p99", "max"
    );
    for (key, label) in [
        ("send", "captured here → sent"),
        ("inject", "arrived here → injected"),
        ("rtt", "round trip to the peer"),
    ] {
        let h = v.get(key).cloned().unwrap_or_default();
        println!(
            "{label:<34} {:>8} {:>8} {:>8} {:>8} {:>8}",
            h.get("count")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            ms(&h, "p50_us"),
            ms(&h, "p95_us"),
            ms(&h, "p99_us"),
            ms(&h, "max_us")
        );
    }
    println!(
        "sent       motion {}, keys/buttons/wheel {}",
        n("motion_sent"),
        n("input_sent")
    );
    println!(
        "received   motion {} ({} out of date), keys/buttons/wheel {}",
        n("motion_received"),
        n("motion_stale"),
        n("input_received")
    );
    let (span, got) = (n("seq_span"), n("seq_received"));
    if span > 0 {
        let lost = span.saturating_sub(got);
        println!(
            "lost       {lost} of {span} packets ({:.2} %)",
            lost as f64 * 100.0 / span as f64
        );
    }
    ExitCode::SUCCESS
}

/// `send <device> <file>...`: send files to a connected device through the
/// running agent.
pub fn send_files(device: &str, files: &[&str]) -> ExitCode {
    use mf_ipc::{Request, request};
    let mut ok = true;
    for f in files {
        let path = match std::fs::canonicalize(f) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{f}: {e}");
                ok = false;
                continue;
            }
        };
        print!("{} → {device} … ", path.display());
        let _ = std::io::Write::flush(&mut std::io::stdout());
        match request(&Request::SendFile {
            device: device.to_owned(),
            path: path.to_string_lossy().into_owned(),
        }) {
            Ok(v) => {
                let bytes = v
                    .get("bytes")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0);
                let secs = v
                    .get("secs")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0);
                let mbps = if secs > 0.0 {
                    bytes as f64 / secs / 1e6
                } else {
                    0.0
                };
                println!(
                    "done ({:.1} MB in {secs:.1} s, {mbps:.1} MB/s)",
                    bytes as f64 / 1e6
                );
            }
            Err(e) => {
                println!("failed");
                eprintln!("  {e}");
                ok = false;
            }
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// `release`: make the running agent give back all input at once.
pub fn release() -> ExitCode {
    match mf_ipc::request(&mf_ipc::Request::Emergency) {
        Ok(_) => {
            println!("local control restored");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// `discover`: list MukiraFlow devices announced on the LAN.
pub fn discover(ctx: &Ctx) -> ExitCode {
    let reg = match ctx.registry() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let disc = match mf_network::Discovery::browse_only() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error: LAN discovery unavailable: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("looking for MukiraFlow devices on the local network (3 s)...");
    std::thread::sleep(Duration::from_secs(3));
    let mut seen = disc.seen();
    disc.shutdown();
    seen.retain(|d| d.fingerprint != ctx.identity.fingerprint());
    seen.sort_by(|a, b| a.name.cmp(&b.name));
    if seen.is_empty() {
        println!(
            "none found. Is `mukiraflow-agent run` running on the other machine, on the same network?"
        );
        return ExitCode::SUCCESS;
    }
    for d in seen {
        let trust = match reg.trust(d.fingerprint) {
            mf_network::Trust::Paired => "paired",
            mf_network::Trust::Revoked => "revoked",
            mf_network::Trust::Unknown => "not paired",
        };
        println!(
            "{:<20} {:<22} {:<11} {}",
            d.fingerprint.short(),
            d.addr,
            trust,
            d.name
        );
    }
    println!("pair with: mukiraflow-agent pair <name>");
    ExitCode::SUCCESS
}

async fn resolve_host(target: &str) -> Result<SocketAddr, String> {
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

pub fn bind(ctx: &Ctx, port: u16) -> Result<Endpoint, String> {
    bind_addr(ctx, SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), port))
}

pub fn bind_addr(ctx: &Ctx, addr: SocketAddr) -> Result<Endpoint, String> {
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
            "{}  {:<8}  {:<9} {:<22} {}",
            d.fingerprint,
            if d.revoked { "revoked" } else { "paired" },
            d.side.map_or("unplaced", Side::as_str),
            d.addr.as_deref().unwrap_or("-"),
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
pub fn agent_running() -> bool {
    mf_ipc::request(&mf_ipc::Request::Status).is_ok()
}

pub fn pair_via_agent(target: Option<&str>) -> ExitCode {
    use mf_ipc::Request;
    use std::io::Write;
    let get = |r: &Request| mf_ipc::request(r).map_err(|e| e.to_string());
    let seq0 = match get(&Request::PairState) {
        Ok(s) => s["seq"].as_u64().unwrap_or(0),
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let started = match target {
        None => get(&Request::PairListen { open: true }),
        Some(t) => get(&Request::PairWith {
            target: t.to_owned(),
        }),
    };
    if let Err(e) = started {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    match target {
        None => {
            let me = get(&Request::Status)
                .ok()
                .and_then(|s| s["device"].as_str().map(str::to_owned))
                .unwrap_or_else(|| "<this computer's name>".into());
            println!(
                "the running agent is waiting for a pairing request (for {} minutes; Ctrl-C to cancel)…\n\
                 on the other device run: mukiraflow-agent pair {me}",
                crate::pairdesk::WINDOW.as_secs() / 60
            );
        }
        Some(t) => println!("asking the running agent to pair with {t}…"),
    }
    let _ = ctrlc_close_window();
    let mut asked = false;
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let s = match get(&Request::PairState) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        };
        if s["seq"].as_u64().unwrap_or(0) > seq0 {
            let last = &s["last"];
            let msg = last["message"].as_str().unwrap_or("finished");
            if last["result"] != "paired" {
                println!("{msg}");
                return ExitCode::FAILURE;
            }
            let name = last["name"]
                .as_str()
                .unwrap_or("the other device")
                .to_owned();
            let fp = last["fingerprint"].as_str().unwrap_or_default().to_owned();
            println!("paired with {name} ({fp})");
            let side = ask_side_blocking(&name);
            if let Err(e) = get(&Request::Layout {
                fingerprint: fp.clone(),
                side,
            }) {
                eprintln!("could not place it: {e}");
            }
            match side {
                Some(s) => println!(
                    "{name} is {} this screen; push the pointer off that edge to control it",
                    side_phrase(s)
                ),
                None => println!(
                    "{name} is not placed. Place it later in the app or with `mukiraflow-agent layout {name} <side>`"
                ),
            }
            return ExitCode::SUCCESS;
        }
        if !s["listening"].as_bool().unwrap_or(false)
            && s["busy"].is_null()
            && s["pending"].is_null()
            && target.is_none()
        {
            println!("the pairing window closed; nothing was paired");
            return ExitCode::FAILURE;
        }
        let p = &s["pending"];
        if !asked && !p.is_null() {
            asked = true;
            println!();
            println!(
                "  peer         {} ({})",
                p["name"].as_str().unwrap_or("?"),
                p["fingerprint"].as_str().unwrap_or("?")
            );
            println!("  pairing code {}", p["code"].as_str().unwrap_or("?"));
            println!();
            println!("Check that the other device shows the SAME code.");
            print!("Do the codes match? [y/N] ");
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            let accept = matches!(line.trim().to_lowercase().as_str(), "y" | "yes");
            if accept {
                println!("waiting for the other device to confirm…");
            }
            if let Err(e) = get(&Request::PairDecide { accept }) {
                eprintln!("error: {e}");
            }
        }
    }
}

fn ctrlc_close_window() -> Result<(), String> {
    let rt = runtime()?;
    std::thread::spawn(move || {
        rt.block_on(async {
            if tokio::signal::ctrl_c().await.is_ok() {
                let _ = mf_ipc::request(&mf_ipc::Request::PairListen { open: false });
                println!();
                std::process::exit(130);
            }
        });
    });
    Ok(())
}

fn side_phrase(s: Side) -> &'static str {
    match s {
        Side::Left => "to the left of",
        Side::Right => "to the right of",
        Side::Above => "above",
        Side::Below => "below",
    }
}

fn ask_side_blocking(name: &str) -> Option<Side> {
    use std::io::Write;
    loop {
        print!(
            "Where is {name}'s screen relative to this one? [left/right/above/below, Enter = none] "
        );
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
            return None;
        }
        if let Some(s) = Side::parse(&line) {
            return Some(s);
        }
    }
}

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
        let port = ep.local_addr().map_err(|e| e.to_string())?.port();
        // Announce while waiting so the other side can `pair <name>`.
        let announce =
            mf_network::Discovery::start(ctx.identity.fingerprint(), &ctx.device_name, Some(port))
                .ok();
        println!(
            "waiting for a pairing request on UDP port {port} (Ctrl-C to cancel)…\n\
             on the other device run: mukiraflow-agent pair {}",
            ctx.device_name
        );
        let session = loop {
            let Some(inc) = ep.accept().await else {
                return Err("endpoint closed".into());
            };
            match Endpoint::complete(inc, Mode::Pairing, &ctx.device_name, &reg).await {
                Ok(s) => break s,
                Err(e) => eprintln!("ignored a connection attempt: {e}"),
            }
        };
        if let Some(d) = announce {
            d.shutdown();
        }
        (ep, session)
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
    // The initiator reached the peer's listening port. The listener only
    // sees the initiator's throwaway port, so it assumes the default.
    let peer_addr = match listen {
        Some(_) => SocketAddr::new(cand.remote_address().ip(), DEFAULT_PORT),
        None => cand.remote_address(),
    };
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
            reg.set_addr(fingerprint, &peer_addr.to_string());
            reg.save(&ctx.registry_path()).map_err(|e| e.to_string())?;
            println!("paired with {name} ({fingerprint}) at {peer_addr}");
            let side = ask_side(&name).await;
            let mut reg = ctx.registry()?;
            reg.set_side(fingerprint, side);
            reg.save(&ctx.registry_path()).map_err(|e| e.to_string())?;
            match side {
                Some(s) => println!(
                    "{name} is {} this screen; push the pointer off that edge to control it",
                    side_phrase(s)
                ),
                None => println!(
                    "{name} is not placed: it can control this machine, but the pointer will not cross to it.\n\
                     Place it later with `mukiraflow-agent layout {} <left|right|above|below>`",
                    fingerprint.short()
                ),
            }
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

/// Ask where the peer's screen is. Empty answer: not placed.
async fn ask_side(name: &str) -> Option<Side> {
    use std::io::Write;
    let prompt = format!(
        "Where is {name}'s screen relative to this one? [left/right/above/below, Enter = none] "
    );
    loop {
        print!("{prompt}");
        let _ = std::io::stdout().flush();
        let line = tokio::task::spawn_blocking(|| {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).map(|_| line)
        })
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
        if line.trim().is_empty() {
            return None;
        }
        if let Some(s) = Side::parse(&line) {
            return Some(s);
        }
    }
}

/// `layout <prefix> <side|none>`: place a paired device's screen.
pub fn layout(ctx: &Ctx, prefix: &str, side: &str) -> ExitCode {
    let side = match side {
        "none" | "-" => None,
        s => match Side::parse(s) {
            Some(s) => Some(s),
            None => {
                eprintln!("side must be left, right, above, below or none");
                return ExitCode::from(64);
            }
        },
    };
    let path = ctx.registry_path();
    let mut reg = match ctx.registry() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let found: Vec<_> = reg
        .find_by_prefix(prefix)
        .iter()
        .map(|d| (d.fingerprint, d.name.clone()))
        .collect();
    let [(fp, name)] = found.as_slice() else {
        eprintln!(
            "`{prefix}` must match exactly one paired device (matched {})",
            found.len()
        );
        return ExitCode::FAILURE;
    };
    reg.set_side(*fp, side);
    if let Err(e) = reg.save(&path) {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    println!(
        "{name}: {}; a running agent applies this within 2 s",
        side.map_or("not placed", Side::as_str)
    );
    ExitCode::SUCCESS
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
        let reply = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match s.control.recv().await {
                    // A running agent also sends its screen, etc.
                    Ok(Some(ControlMessage::HeartbeatAck { echoed_micros })) => {
                        return Ok(Some(ControlMessage::HeartbeatAck { echoed_micros }));
                    }
                    Ok(Some(_)) => {}
                    other => return other,
                }
            }
        })
        .await;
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

/// `remote-test <host[:port]>`: drive a paired device's pointer without
/// local capture. Takes control with a proper Grant, puts a test line on
/// the peer's clipboard, traces a square inside the peer's screen with
/// motion datagrams, then revokes. Never clicks or types. Prints where the peer reported its screen and the grant latency.
pub fn remote_test(ctx: &Ctx, target: &str) -> ExitCode {
    let result = runtime().and_then(|rt| rt.block_on(remote_test_async(ctx, target)));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Next Screen/GrantAccepted/GrantRejected on the control stream, skipping
/// anything else, within 3 s.
async fn wait(
    s: &mut mf_network::Session,
) -> Result<Result<ControlMessage, String>, tokio::time::error::Elapsed> {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match s.control.recv().await {
                Ok(Some(
                    m @ (ControlMessage::Screen(_)
                    | ControlMessage::GrantAccepted { .. }
                    | ControlMessage::GrantRejected { .. }),
                )) => return Ok(m),
                Ok(Some(_)) => {}
                Ok(None) => return Err("peer closed the control stream".to_owned()),
                Err(e) => return Err(e.to_string()),
            }
        }
    })
    .await
}

async fn remote_test_async(ctx: &Ctx, target: &str) -> Result<(), String> {
    use mf_protocol::{Epoch, MotionDatagram, Point, Seq};
    let reg = ctx.registry()?;
    let addr = resolve(target).await?;
    let ep = bind(ctx, 0)?;
    let mut s = ep
        .connect(addr, Mode::Normal, &ctx.device_name, &reg)
        .await
        .map_err(|e| e.to_string())?;
    let screen = match wait(&mut s).await {
        Ok(Ok(ControlMessage::Screen(r))) => r,
        Ok(Ok(other)) => return Err(format!("expected Screen, got {other:?}")),
        Ok(Err(e)) => return Err(e),
        Err(_) => {
            return Err(
                "peer did not send its screen (is `mukiraflow-agent run` running there?)".into(),
            );
        }
    };
    println!(
        "{} screen: {}x{} at ({},{})",
        s.peer.name, screen.w, screen.h, screen.x, screen.y
    );
    let (cx, cy) = (screen.x + screen.w / 2, screen.y + screen.h / 2);
    let r = (screen.w.min(screen.h) / 4).max(1);
    // A fresh epoch per run, from the clock (0 is reserved).
    let epoch = Epoch(
        (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_secs()) as u32)
            .max(1),
    );
    let t0 = Instant::now();
    s.control
        .send(&ControlMessage::Grant {
            epoch,
            entry: Point::new(cx, cy),
        })
        .await
        .map_err(|e| e.to_string())?;
    match wait(&mut s).await {
        Ok(Ok(ControlMessage::GrantAccepted { epoch: e })) if e == epoch => {}
        Ok(Ok(other)) => return Err(format!("grant not accepted: {other:?}")),
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err("no answer to the grant".into()),
    }
    println!(
        "grant accepted in {:.1} ms",
        t0.elapsed().as_secs_f64() * 1e3
    );
    // Clipboard check: the peer should be able to paste this line now.
    let clip = format!("MukiraFlow remote-test from {}", ctx.device_name);
    match s.send_clipboard_text(&clip).await {
        Ok(()) => println!("sent clipboard text: {clip:?}"),
        Err(e) => println!("clipboard not sent: {e}"),
    }
    let corners = [
        Point::new(cx - r, cy - r),
        Point::new(cx + r, cy - r),
        Point::new(cx + r, cy + r),
        Point::new(cx - r, cy + r),
        Point::new(cx - r, cy - r),
    ];
    let mut seq = 0u32;
    let mut last = Point::new(cx, cy);
    for c in corners {
        // 30 steps per side at ~120 Hz.
        for i in 1..=30 {
            let p = Point::new(
                last.x + (c.x - last.x) * i / 30,
                last.y + (c.y - last.y) * i / 30,
            );
            seq += 1;
            s.send_motion(&MotionDatagram {
                epoch,
                seq: Seq(seq),
                pos: p,
            })
            .map_err(|e| e.to_string())?;
            tokio::time::sleep(Duration::from_millis(8)).await;
        }
        last = c;
        println!("  at ({}, {})", c.x, c.y);
        // Heartbeat so the peer's 1 s watchdog stays fed.
        s.control
            .send(&ControlMessage::Heartbeat { sent_micros: 0 })
            .await
            .map_err(|e| e.to_string())?;
    }
    s.control
        .send(&ControlMessage::Revoke { epoch })
        .await
        .map_err(|e| e.to_string())?;
    s.close().await;
    ep.wait_idle().await;
    println!("done; control returned to {}", target);
    Ok(())
}

/// The agent's main loop: input engine plus connection manager, until
/// `shutdown` resolves. Everything injected is released on the way out.
pub async fn run_agent(
    ctx: Ctx,
    cfg: &mf_config::Config,
    timings: mf_input_core::Timings,
    shutdown: impl Future<Output = ()>,
) -> Result<(), String> {
    let port = cfg.network.port;
    let ep = bind(&ctx, port)?;
    let disc = if cfg.network.discovery {
        match mf_network::Discovery::start(ctx.identity.fingerprint(), &ctx.device_name, Some(port))
        {
            Ok(d) => {
                tracing::info!("announcing on the local network (mDNS)");
                Some(std::sync::Arc::new(d))
            }
            Err(e) => {
                tracing::warn!("LAN discovery unavailable, using stored addresses only: {e}");
                None
            }
        }
    } else {
        None
    };
    let (cap_tx, cap_rx) = tokio::sync::mpsc::channel(1024);
    let (capture, injector, later) = crate::capture::start(cap_tx);
    let capture_later = later.map(|f| {
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let _ = tx.send(f.await);
        });
        rx
    });
    let opts = ServeOptions {
        capture_later,
        disc: disc.clone(),
        ipc: Some(mf_ipc::endpoint()),
        clipboard: cfg.clipboard.enabled,
        inbox: crate::peers::Inbox::from_config(&cfg.files),
    };
    serve(ctx, ep, opts, timings, capture, injector, cap_rx, shutdown).await;
    if let Some(d) = disc {
        d.shutdown();
    }
    Ok(())
}

/// Optional services around the input engine.
#[derive(Debug, Default)]
pub struct ServeOptions {
    /// LAN discovery (announcing and finding devices).
    pub disc: Option<std::sync::Arc<mf_network::Discovery>>,
    /// Local control interface endpoint.
    pub ipc: Option<String>,
    /// Share the clipboard at handoff.
    pub clipboard: bool,
    /// Accept files from paired devices into this folder.
    pub inbox: Option<crate::peers::Inbox>,
    pub capture_later: Option<tokio::sync::oneshot::Receiver<crate::capture::CaptureCtl>>,
}

/// Run the engine and connection manager on a bound endpoint with the given
/// capture and injection backends (tests pass scripted ones).
#[allow(clippy::too_many_arguments)]
pub async fn serve(
    ctx: Ctx,
    ep: Endpoint,
    opts: ServeOptions,
    timings: mf_input_core::Timings,
    capture: crate::capture::CaptureCtl,
    injector: Option<Box<dyn mf_platform::input::Injector>>,
    mut cap_rx: tokio::sync::mpsc::Receiver<mf_platform::input::CaptureEvent>,
    shutdown: impl Future<Output = ()>,
) {
    use std::sync::Arc;
    use tokio::sync::{mpsc, oneshot, watch};

    if let Ok(addr) = ep.local_addr() {
        tracing::info!(%addr, fingerprint = %ctx.identity.fingerprint(), "listening for paired devices");
    }
    let (engine_tx, engine_rx) = mpsc::channel(1024);
    let ServeOptions {
        disc,
        ipc,
        clipboard,
        inbox,
        capture_later,
    } = opts;
    let clip = if clipboard {
        crate::clipboard::ClipSync::open()
    } else {
        None
    };
    let engine =
        crate::engine::Engine::new(ctx.identity.fingerprint(), timings, capture, injector, clip);
    let (stop_engine, engine_stop_rx) = oneshot::channel();
    let engine_task = tokio::spawn(engine.run(engine_rx, engine_stop_rx));
    if let Some(rx) = capture_later {
        let tx = engine_tx.clone();
        tokio::spawn(async move {
            if let Ok(c) = rx.await {
                let _ = tx.send(crate::engine::EngineIn::CaptureReady(c)).await;
            }
        });
    }
    // Captured local input goes to the engine.
    let fwd = engine_tx.clone();
    let forwarder = tokio::spawn(async move {
        while let Some(ev) = cap_rx.recv().await {
            if fwd
                .send(crate::engine::EngineIn::Capture(
                    ev,
                    std::time::Instant::now(),
                ))
                .await
                .is_err()
            {
                break;
            }
        }
    });
    let (stop_peers, peers_stop_rx) = watch::channel(false);
    let ctx = Arc::new(ctx);
    let desk = Arc::new(crate::pairdesk::PairDesk::default());
    let board: Arc<crate::transfers::Board> = inbox
        .as_ref()
        .map_or_else(Arc::default, |i| i.board.clone());
    let (quit_tx, mut quit_rx) = watch::channel(false);
    let ipc_task = ipc.map(|endpoint| {
        let shared = crate::ipc::Shared {
            ctx: ctx.clone(),
            engine: engine_tx.clone(),
            disc: disc.clone(),
            ep: ep.clone(),
            pair: desk.clone(),
            quit: quit_tx.clone(),
            transfers: board.clone(),
        };
        tokio::spawn(crate::ipc::serve(shared, endpoint, stop_peers.subscribe()))
    });
    let peers = tokio::spawn(crate::peers::run(
        ctx,
        ep.clone(),
        disc,
        inbox,
        desk,
        engine_tx,
        peers_stop_rx,
    ));

    tokio::select! {
        _ = shutdown => {}
        _ = quit_rx.changed() => {}
    }
    // Engine first: it releases injected input and returns local control
    // while the links can still carry Revoke/Goodbye.
    let _ = stop_engine.send(());
    let _ = engine_task.await;
    forwarder.abort();
    let _ = stop_peers.send(true);
    let _ = peers.await;
    if let Some(t) = ipc_task {
        let _ = t.await;
    }
    ep.close();
    let _ = tokio::time::timeout(Duration::from_secs(1), ep.wait_idle()).await;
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
