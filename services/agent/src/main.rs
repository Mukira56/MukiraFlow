//! MukiraFlow background agent.
//!
//! What this binary does today (Milestone 2, networking):
//! * `run`: load configuration, start logging, probe the environment, then
//!   accept authenticated connections from paired devices on UDP
//!   `network.port` and answer heartbeats until Ctrl-C / SIGTERM. Input
//!   injection is Milestone 3.
//! * `identity`, `pair`, `devices`, `revoke`, `ping`: see USAGE.
//! * `probe [--json]`: print the environment report and exit with status 2
//!   if any blocker was found.
//! * `paths`: print the config and log locations.

use std::process::ExitCode;

mod autostart;
mod capture;
mod clipboard;
#[cfg(test)]
mod e2e_tests;
mod engine;
mod ipc;
mod net;
mod pairdesk;
mod peers;
mod transfers;

use mf_config::{Config, Paths};
use mf_diagnostics::{LogSettings, init_logging};
use mf_input_core::Timings;
use mf_platform::{EnvironmentReport, Severity};

const USAGE: &str = "\
usage: mukiraflow-agent <command>

commands:
  run            start the agent (foreground)
  status         what the running agent is doing
  stats          input timing and packet counts since the agent started
  install        copy this program to your user folder and start it at login
  uninstall      stop starting at login (keeps pairings)
  release        make the running agent give back all input now
  send <device> <file>...
                 send files to a connected device (saved in its
                 Downloads/MukiraFlow folder)
  probe [--json] report environment readiness; exit 2 if blockers found
  paths          show configuration and log locations
  identity       show this device's name and key fingerprint
  pair --listen [port]
                 wait for a device to pair with this one
  pair <host[:port] | device name>
                 pair with a device that is waiting (`pair --listen`)
  devices        list paired and revoked devices
  discover       list MukiraFlow devices on the local network
  revoke <fingerprint-prefix>
                 stop trusting a paired device
  layout <fingerprint-prefix> <left|right|above|below|none>
                 say where a paired device's screen is
  ping <host[:port] | device name> [count]
                 authenticated round-trip test to a paired device
  remote-test <host[:port] | device name>
                 move a paired device's pointer in a square and set its
                 clipboard to a test line (no clicks/keys)
  --version      print version information";

fn report(r: Result<String, String>) -> ExitCode {
    match r {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    #[cfg(windows)]
    mf_platform::windows::enable_per_monitor_dpi_awareness();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["run"] => run(),
        ["probe"] => probe(false),
        ["probe", "--json"] => probe(true),
        ["paths"] => paths(),
        ["identity"] => with_net(net::identity),
        ["devices"] => with_net(net::devices),
        ["discover"] => with_net(net::discover),
        ["status"] => net::status(),
        ["stats"] => net::stats(),
        ["install"] => report(autostart::install()),
        ["uninstall"] => report(autostart::uninstall()),
        ["release"] => net::release(),
        ["send", device, files @ ..] if !files.is_empty() => net::send_files(device, files),
        ["revoke", prefix] => with_net(|c| net::revoke(c, prefix)),
        ["layout", prefix, side] => with_net(|c| net::layout(c, prefix, side)),
        ["pair", "--listen"] if net::agent_running() => net::pair_via_agent(None),
        ["pair", target] if *target != "--listen" && net::agent_running() => {
            net::pair_via_agent(Some(target))
        }
        ["pair", "--listen"] => with_net(|c| net::pair(c, Some(DEFAULT_PORT), None)),
        ["pair", "--listen", port] => match port.parse() {
            Ok(p) => with_net(|c| net::pair(c, Some(p), None)),
            Err(_) => usage_error(),
        },
        ["pair", target] => with_net(|c| net::pair(c, None, Some(target))),
        ["ping", target] => with_net(|c| net::ping(c, target, 10)),
        ["remote-test", target] => with_net(|c| net::remote_test(c, target)),
        ["ping", target, n] => match n.parse() {
            Ok(n) if n > 0 => with_net(|c| net::ping(c, target, n)),
            _ => usage_error(),
        },
        ["--version"] | ["-V"] => {
            println!(
                "mukiraflow-agent {} (protocol {})",
                env!("CARGO_PKG_VERSION"),
                mf_protocol::version::CURRENT
            );
            ExitCode::SUCCESS
        }
        ["--help"] | ["-h"] | ["help"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => usage_error(),
    }
}

const DEFAULT_PORT: u16 = mf_network::transport::DEFAULT_PORT;

fn usage_error() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(64)
}

/// Load paths, config and identity, then run a networking command.
fn with_net(f: impl FnOnce(&net::Ctx) -> ExitCode) -> ExitCode {
    let ctx = Paths::discover().map_err(|e| e.to_string()).and_then(|p| {
        let cfg = Config::load(&p.config_file()).map_err(|e| e.to_string())?;
        net::Ctx::load(p, &cfg.device.name)
    });
    match ctx {
        Ok(ctx) => f(&ctx),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn timings(cfg: &Config) -> Timings {
    Timings {
        transition_timeout: cfg.input.transition_timeout(),
        recovery_timeout: cfg.input.recovery_timeout(),
        heartbeat_interval: cfg.input.heartbeat_interval(),
        watchdog_timeout: cfg.input.watchdog_timeout(),
    }
}

fn run() -> ExitCode {
    let paths = match Paths::discover() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let cfg = match Config::load(&paths.config_file()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let _log = match init_logging(&LogSettings {
        level: cfg.logging.level.as_str().to_owned(),
        file_dir: cfg.logging.to_file.then(|| paths.log_dir()),
        file_prefix: "agent".into(),
        max_files: cfg.logging.max_files.into(),
    }) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };

    let name = net::device_name(&cfg.device.name);
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        protocol = %mf_protocol::version::CURRENT,
        device = %name,
        config = %paths.config_file().display(),
        "agent starting"
    );
    tracing::debug!(timings = ?timings(&cfg), "input timings");

    let report = mf_platform::probe();
    for f in &report.findings {
        match f.severity {
            Severity::Blocker => tracing::error!(code = f.code, "{}", f.message),
            Severity::Warning => tracing::warn!(code = f.code, "{}", f.message),
            Severity::Info => tracing::info!(code = f.code, "{}", f.message),
        }
    }

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            tracing::error!(error = %e, "failed to start async runtime");
            return ExitCode::FAILURE;
        }
    };
    let ctx = match net::Ctx::load(paths, &cfg.device.name) {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("device identity unavailable: {e}");
            return ExitCode::FAILURE;
        }
    };
    let shutdown = async {
        match shutdown_signal().await {
            Ok(signal) => tracing::info!(signal, "shutdown requested"),
            Err(e) => tracing::error!(error = %e, "signal handling failed; stopping"),
        }
    };
    match rt.block_on(net::run_agent(ctx, &cfg, timings(&cfg), shutdown)) {
        Ok(()) => {
            tracing::info!("agent stopped cleanly");
            ExitCode::SUCCESS
        }
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Resolve when the process is asked to stop.
async fn shutdown_signal() -> std::io::Result<&'static str> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        tokio::select! {
            r = tokio::signal::ctrl_c() => r.map(|()| "SIGINT"),
            _ = term.recv() => Ok("SIGTERM"),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await.map(|()| "ctrl-c")
    }
}

fn probe(json: bool) -> ExitCode {
    let report = mf_platform::probe();
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print_report(&report);
    }
    if report
        .findings
        .iter()
        .any(|f| f.severity == Severity::Blocker)
    {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    }
}

fn print_report(r: &EnvironmentReport) {
    println!("MukiraFlow environment probe");
    println!(
        "  host      {} ({} / {})",
        r.hostname.as_deref().unwrap_or("?"),
        r.os,
        r.arch
    );
    if let Some(l) = &r.linux {
        let opt = |o: &Option<String>| o.clone().unwrap_or_else(|| "-".into());
        println!("  distro    {}", opt(&l.distro));
        println!("  kernel    {}", opt(&l.kernel));
        println!(
            "  display   {:?} (XDG_SESSION_TYPE={}, WAYLAND_DISPLAY={}, DISPLAY={})",
            l.display_server,
            opt(&l.session_type),
            opt(&l.wayland_display),
            opt(&l.x11_display)
        );
        println!("  desktop   {}", opt(&l.desktop));
        println!("  root      {}", l.is_root);
        println!("  input grp {}", l.in_input_group);
        println!("  uinput    {:?}", l.uinput);
        println!("  clipboard {:?}", l.clipboard_tools);
        println!("  devices:");
        for d in &l.input_devices {
            println!(
                "    {:<9} {:<18} {:<18} {}",
                format!("{:?}", d.kind),
                d.node.as_deref().unwrap_or("-"),
                format!("{:?}", d.access),
                d.name
            );
        }
    }
    if let Some(w) = &r.windows {
        println!(
            "  windows   {} {} build {}.{}",
            w.product.as_deref().unwrap_or("?"),
            w.display_version.as_deref().unwrap_or(""),
            w.build.map_or("?".into(), |b| b.to_string()),
            w.ubr.map_or("?".into(), |b| b.to_string())
        );
        println!("  integrity {:?}", w.integrity);
        println!("  rdp       {}", w.remote_session);
        println!("  dpi-aware {}", w.per_monitor_dpi_aware);
        println!("  monitors:");
        for m in &w.monitors {
            println!(
                "    {} {}x{} at ({},{}) dpi={} {}",
                m.device,
                m.width,
                m.height,
                m.x,
                m.y,
                m.dpi.map_or("?".into(), |d| d.to_string()),
                if m.primary { "primary" } else { "" }
            );
        }
    }
    println!("findings:");
    if r.findings.is_empty() {
        println!("  none");
    }
    for f in &r.findings {
        println!("  [{:?}] {}: {}", f.severity, f.code, f.message);
    }
}

fn paths() -> ExitCode {
    match Paths::discover() {
        Ok(p) => {
            println!("config file: {}", p.config_file().display());
            println!("log dir:     {}", p.log_dir().display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
