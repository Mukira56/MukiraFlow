# Changelog

All notable changes are recorded here. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.1.0-preview.4] — 2026-12-16

### Added — transfer progress
- File transfers show their progress in the app: a bar and "42 % · 1.2 GB of 3.0 GB" on the file's row,
  and a compact meter in the sidebar, visible from every screen, while anything moves.
- Incoming files now appear in the app as well (from whom, progress, then where they were saved).
- `status` includes the agent's live transfers; the app polls every 400 ms while one is active.
- **Cancel** on any transfer in progress or waiting, on either computer. A cancelled receive deletes its
  partial file, and the sender is told it was cancelled there. New control request `cancel-transfer`.

### Fixed — Start the agent on Windows
- **Start the agent** in the desktop app failed on Windows with "the agent was installed but did not
  start". `install` launched the agent through `conhost --headless`, which exits as soon as its input
  ends, and the app runs `install` with its input closed. `install` now starts the agent directly,
  without a window and without passing on its own input and output handles, so the app no longer
  waits on an agent that keeps them open. Starting at sign-in is unchanged.

### Changed
- Placing a computer in the app takes effect at once (it waited for the next 2-second scan).

## [0.1.0-preview.3] — 2026-12-16

### Added — measurement
- `mukiraflow-agent stats`: input timing (captured → sent, arrived → injected), round trip, packets
  sent and received, and motion lost, since the agent started. Works against agents already released.
- `docs/AUDIT.md`, and real-use measurements in both directions in `docs/PERFORMANCE.md`.

## [0.1.0-preview.2] — 2026-12-16

### Fixed — input reliability
- After the pointer comes back from another computer, the edge it crossed stays off for 750 ms. Before,
  a small movement toward it sent the pointer straight back, and it had to be shaken inward.
- With Linux sharing on, the agent serves at once instead of waiting for the InputCapture portal (3–39 s
  measured, up to 60 s). Sharing switches on when the portal answers.
- If captured input ever arrives faster than the agent can handle it, the session ends safely: everything
  is released on both computers and the pointer is returned. Before, a dropped key-up could leave a key
  held on the other computer.

### Changed — two-way control from Linux
- On Linux, sharing this computer's keyboard and mouse through the XDG InputCapture portal is now on by
  default. Before, it was opt-in with `MUKIRAFLOW_CAPTURE=portal`. Set `MUKIRAFLOW_CAPTURE=off` to turn
  it off. Verified on KDE Plasma 6.3 Wayland: Parrot took control of a paired Windows laptop across the
  screen edge.

### Added — updates
- **Check for updates** in the desktop app. It reads a signed feed from the public
  `Mukira56/MukiraFlow-releases` repository, verifies the update's signature
  (tauri-plugin-updater), installs it and restarts the app.
- The app ships with the agent inside. **Start the agent** installs and starts it when none is
  running. **Update the agent** replaces an older running agent: the agent now accepts a `quit` request.
- Release workflow: signed Windows installer (per-user NSIS) and Linux AppImage, each with the agent
  inside, plus `latest.json`, published to both repositories. The tag must equal the workspace version.
- The workspace version is now `0.1.0-preview.2`.
- `docs/RELEASING.md`: secrets, the signing key, and how to cut a release.

### Added — pairing through the running agent and from the desktop app
- `pair --listen` and `pair <device>` work while the agent runs. Before, they failed because the agent
  already held UDP port 47800. The agent accepts pairing connections only while its pairing window
  is open (5 minutes, one pairing at a time), and refuses them otherwise during the handshake.
- Desktop app: **Devices → Let a computer pair with this one**, **Pair** next to computers found on the
  network, and pairing by name or address. While a pairing waits, a prompt shows the six-digit code with
  **The codes match** / **They don't match**.
- New control requests `pair-listen`, `pair-with`, `pair-decide`, `pair-state`. `status` includes the
  pairing state.

### Changed
- The Windows agent links the C runtime statically, so it no longer needs the Visual C++
  Redistributable.

### Docs
- `docs/INSTALL.md`: requirements, Windows and Linux installation, pairing, and steps for Claude Code.

### Added — sending files from the desktop app
- Drag files from the file manager onto a connected computer in the Desk
  view (or anywhere in the window when only one is connected), or use
  **Send files…** next to it. The Files list shows each file as waiting,
  sending, sent (size and time), or not sent with the other computer's reason.
- The app uses the system file picker (tauri-plugin-dialog, `dialog:allow-open`
  only).

### Added — desktop app
- **New desktop app screens** following `apps/desktop/DESIGN.md`:
  * **Desk**: a to-scale plan of this screen and its neighbours, where the
    crossing edge lights up while control is away. Clicking an empty side
    places a device there.
  * **Devices**: paired, revoked and nearby devices, with revocation that
    asks for confirmation in place.
  * A full-width **Take back control** button whenever control is away.
  * A plain **agent not running** screen with the command to start the agent.
- Light and dark themes; narrow layout below 720 px. In a browser,
  `npm run dev` shows a mock agent (`?scenario=idle|controlling|controlled|unplaced|empty|down`,
  `&screen=devices`), so the UI can be checked without the agent.

### Added — Milestone 6 (file transfer)
- **`mukiraflow-agent send <device> <file>...`** sends files through the running
  agent's existing link. The other computer saves them to
  `Downloads/MukiraFlow` (`[files] dir`). The command reports "done" only
  after the receiver has synced and renamed the file. 50 MB arrived in 2.2 s
  over loopback QUIC on the test laptop (~23 MB/s, CPU-bound on an i5-6300U).
- The receiver never overwrites (`name (1).ext`), reduces names to a safe
  base name, enforces `[files] max_mb` (default 4096) and tells the sender
  why it refused. `[files] enabled = false` refuses everything.

### Added — Milestone 5 (clipboard, text)
- **The clipboard follows the pointer.** When control moves to another
  computer, that computer receives your clipboard text. When control comes
  back, whatever was copied there comes back too. Nothing is sent otherwise,
  and an unchanged item is never re-sent. `[clipboard] enabled = false` keeps
  the clipboard on this computer.
- Clipboard items use their own lowest-priority QUIC stream (kind `0x02`),
  so a large copy never delays input. Limit 8 MiB.
- Linux: wlr data-control (no window needed; verified on KDE Plasma 6.3
  Wayland). Windows: the system clipboard API.
- `remote-test` also sets a test line on the peer's clipboard.

- **`install` / `uninstall`** (Milestone 9, per user, no admin rights): copy
  the agent to `~/.local/bin` (Windows: `%LOCALAPPDATA%\Programs\MukiraFlow`)
  and start it at login: an XDG autostart entry on Linux, an `HKCU\…\Run`
  value with a hidden console on Windows. Refuses to install over a running
  agent. Uninstall keeps pairings.

### Changed
- A device name given to `pair`, `ping` or `remote-test` is looked up on the
  LAN before DNS. A host name can match a device name with a different
  port.
- The startup check no longer reports missing `/dev/input` read access as a
  blocker on Wayland, where capture uses the InputCapture portal.

### Added — Milestone 2 (completion)
- **LAN discovery (mDNS).** The agent announces itself while running or
  waiting to pair. Paired devices are found at their current address even
  after DHCP moves them. `discover` lists devices on the network;
  `pair <device name>` works without an IP. `[network] discovery` turns it off.
- **Local control interface** (Unix socket / named pipe, one JSON line each
  way) for the CLI and the desktop app: `status`, `devices`, `layout`,
  `revoke`, `emergency`. New commands: `status`, `release`.
- Revoking a device now closes its live session within 2 s.

### Added — Milestone 3 (input sharing, part 1)
- **Receiver path on Linux, verified on real hardware.** A uinput virtual
  absolute pointer and keyboard, sized to the desktop detected from
  `kscreen-doctor` (KDE, logical pixels) or `xrandr`. Positions land on the
  exact pixel under KWin/Wayland.
- **Windows capture and injection** (low-level hooks + `SendInput` with scan
  codes). Compiled and linted in CI; not yet run on a Windows machine.
- **Input engine** in the agent: one task owns the ownership machine (our
  input) and the receiver state (a peer's input). It handles edge
  handoff, the remote-cursor model, ordered key/button/wheel forwarding,
  heartbeats, the watchdog and emergency release.
- **Connection manager**: accepts paired devices, re-dials known ones with
  backoff (1–30 s), learns addresses, and applies layout changes without a
  restart.
- **Linux capture (experimental, off by default)** through the XDG InputCapture
  portal and libei: edge barriers only on sides that have a peer. Enable it
  with `MUKIRAFLOW_CAPTURE=portal`. Not yet verified on hardware.
- `mf-input-core`: `keymap` (HID ↔ evdev ↔ Windows scan codes) and `layout`
  (edge entry/return mapping, remote cursor).
- Protocol: `Rect`, `Side`, `ControlMessage::Screen` (11).
- Agent: `layout <device> <side>`; `pair` now records the peer's address and
  asks where its screen is; `remote-test <host>` drives a peer's pointer
  (diagnostic; no clicks or keys).
- End-to-end tests: two full agents over loopback QUIC with scripted capture.

### Fixed (Milestone 3, found on hardware)
- A uinput move to the same raw value as the previous one was dropped by the
  kernel. After the physical mouse moved, a remote click could land in the
  wrong place. Repeated values are now nudged within the frame.
- Absolute positions were off by one pixel: we used `(W−1)/65535` instead of
  libinput's `W/65536`.
- Smooth-scroll deltas smaller than one notch never produced legacy wheel
  events; they now accumulate.
- A key held down by the controller was re-injected as a fresh press, not
  as an evdev auto-repeat.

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
