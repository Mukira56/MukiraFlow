# Changelog

All notable changes are recorded here. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added — Milestone 2 (networking, part 1)
- `mf-network`: long-term Ed25519 device identity (DPAPI on Windows, a 0600
  file on Linux; a loose-permission key file is refused), pinned-key mutual
  TLS 1.3 over QUIC (quinn + rustls/aws-lc-rs, post-quantum hybrid key
  exchange preferred, 0-RTT disabled), trust enforcement right after the
  handshake, the Hello/version handshake, control stream, prioritised input
  stream with a stream-kind byte, motion datagrams (malformed ones counted
  and dropped), SAS pairing over the TLS exporter, and a device registry
  with revocation.
- Protocol: `ControlMessage::PairingConfirmed` (9) and `PairingRejected`
  (10), appended, with golden-byte tests.
- Agent: `identity`, `pair --listen [port]`, `pair <host[:port]>`,
  `devices`, `revoke <prefix>`, `ping <host[:port]> [count]`; `run` now
  accepts paired devices on `[network] port` (default 47800) and answers
  heartbeats.
- Loopback QUIC integration tests: pairing, refusal of unpaired, one-sided
  and revoked peers, mode separation, input ordering, datagrams.

### Fixed (Milestone 2)
- The first connection of each process took 155–266 ms because aws-lc
  seeded its RNG inside the TLS handshake. Endpoints now seed it at bind;
  setup takes about 2 ms on loopback.

### Added — Milestone 1 (foundation)
- Cargo workspace (Rust 2024 edition) with strict lints: undocumented
  `unsafe`, `todo!` and `unimplemented!` are denied.
- `mf-protocol`: wire protocol 1.0, covering control, input and motion
  messages, postcard encoding, length-prefixed framing with per-channel size
  limits, version negotiation, golden-byte compatibility tests, and property
  tests against hostile input.
- `mf-input-core`: the controller ownership state machine (five states,
  emergency restore, recovery), receiver-side epoch and sequence filtering
  with a motion fence, a held-input tracker with ordered release-all, and a
  watchdog.
- `mf-config`: validated TOML configuration with atomic save.
- `mf-diagnostics`: structured logging with a non-blocking rotating file
  appender, and a lock-free latency histogram.
- `mf-platform`: a read-only environment probe for Linux (display server,
  uinput, evdev devices, input group, clipboard tools) and Windows (build,
  integrity level, monitors/DPI, RDP).
- `mukiraflow-agent`: `run`, `probe [--json]` and `paths` commands.
- Tauri 2 desktop app with Overview and Diagnostics screens.
- GitHub Actions: Windows and Linux format, clippy, test, frontend lint and
  build, benchmark compile, and agent artifacts (including a static Linux
  musl binary).
- Documentation: architecture, protocol, security model, performance,
  testing, build guides, environment report, ADRs 0001–0004.

### Fixed (found by the test suite before first release)
- `InputEvent::validate` used `i32::abs()` on untrusted wheel deltas. An
  `i32::MIN` value panicked in debug builds and wrapped negative in release,
  passing validation. It now uses `unsigned_abs()`, and the property tests
  call `validate()` on arbitrary events.
- The probe reported Windows 11 as "Windows 10" (the registry `ProductName`
  quirk); the build number now decides.
