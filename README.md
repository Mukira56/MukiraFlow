# MukiraFlow

Share one keyboard and mouse across computers on your local network, with
clipboard and files to follow. Native, encrypted and local-only, with no
cloud or account. Targets: **Windows 11** and **Parrot OS** (X11 and
Wayland), with an architecture built for more.

> **Status: 0.1.0, Milestone 1 (foundation).** MukiraFlow cannot share
> input yet. Read on to see exactly what exists.

## What works today

* **Environment probe.** `mukiraflow-agent probe` reports:
  * on Linux: the display server, uinput and evdev permissions, and
    clipboard tooling;
  * on Windows: the build, integrity level, monitors and DPI;
  * on both: actionable findings.
* **Background agent lifecycle.** It loads and validates config, writes
  structured logs (rotating, non-blocking), and shuts down cleanly on
  Ctrl-C or SIGTERM.
* **Desktop app (Tauri 2).** An overview screen and a live diagnostics
  screen.
* **Core input logic, tested but not yet connected to the OS or the
  network:**
  * the wire protocol with bounded framing and version negotiation;
  * the input-ownership state machine;
  * receiver-side stale-event filtering;
  * the stuck-key guarantee (release everything held, plus a watchdog).
* **Instrumentation.** A lock-free latency histogram (P50/P95/P99/P99.9).

## What does not exist yet

Networking, pairing, input capture and injection, screen switching,
clipboard, file transfer and installers. See the roadmap below.

## Quick start

```sh
cd apps/desktop && npm ci && npm run build && cd ../..
cargo test --workspace
cargo run -p mukiraflow-agent -- probe
cd apps/desktop && npm run tauri dev
```

Platform setup: [Windows](docs/BUILDING_WINDOWS.md) · [Linux](docs/BUILDING_LINUX.md)

## Documentation

[Architecture](docs/ARCHITECTURE.md) · [Network protocol](docs/NETWORK_PROTOCOL.md) ·
[Security model](docs/SECURITY_MODEL.md) · [Security policy](SECURITY.md) ·
[Performance](docs/PERFORMANCE.md) · [Testing](docs/TESTING.md) ·
[Development](docs/DEVELOPMENT.md) · [Environment report](docs/ENVIRONMENT_REPORT.md) ·
[Decisions](docs/adr/) · [Changelog](CHANGELOG.md)

## Roadmap

| Milestone | Scope | State |
|---|---|---|
| 0 | Environment discovery | done (Windows); Parrot pending probe run |
| 1 | Foundation | in progress, see CHANGELOG |
| 2 | Identity, pairing, QUIC, agent IPC | next |
| 3 | Input capture and injection | |
| 4 | Screen topology and edge switching | |
| 5 | Clipboard | |
| 6 | File transfer | |
| 7 | Drag and drop | |
| 8 | Multi-device layouts | |
| 9 | Hardening, installers, updates | |
