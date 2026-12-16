# MukiraFlow

Share one keyboard and mouse across computers on your local network, with
clipboard and files to follow. Native, encrypted and local-only, with no
cloud or account. Targets: **Windows 11** and **Parrot OS** (X11 and
Wayland), with an architecture built for more.

> **Status: 0.1.0, Milestone 3 in progress (input sharing).** A Windows PC
> can control a Linux machine (receiver side verified on Parrot/KDE Wayland;
> the Windows controller side is built but not yet run on Windows). Linux
> cannot share its own keyboard and mouse yet. Read on to see exactly what
> exists.

## What works today

![The Desk view while controlling another computer: two screen outlines with the crossing edge drawn in orange](docs/screenshots/desk-controlling.png)

*The desktop app's Desk view (rendered from the development mock, so names and
numbers are illustrative). The orange edge is where the pointer crossed.*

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
* **Encrypted pairing and connections** (`mf-network`). Each device has an
  Ed25519 identity. Devices pair by comparing a 6-digit code on both
  screens, then connect over QUIC/TLS 1.3 with pinned keys. Unpaired and
  revoked devices are refused. CLI only for now:

  ```sh
  # on the Parrot machine                 # on the Windows PC
  mukiraflow-agent pair --listen          mukiraflow-agent pair parrot
  #   (the name it prints; or its IP)
  # compare the codes, type y on both; on Windows answer "right" (or
  # wherever the Parrot screen physically is); on Parrot press Enter
  mukiraflow-agent run                    mukiraflow-agent run
  ```

  Then push the Windows pointer off that edge: it appears on the Parrot
  screen, and the keyboard follows. Push it back to return. Ctrl+Alt+F12
  on Windows always takes control back. To test the Parrot side alone:
  `mukiraflow-agent remote-test parrot` from any paired machine.
  To have it start by itself at login, run `mukiraflow-agent install`
  once on each computer (no admin rights; `uninstall` undoes it).
  `mukiraflow-agent status` shows what a running agent is doing, and
  `mukiraflow-agent release` takes control back from a script.

  On Windows, the firewall asks the first time the agent listens. Allow
  **Private** networks only. The installer (M9) will add the rule itself.
* **Instrumentation.** A lock-free latency histogram (P50/P95/P99/P99.9).

## What does not exist yet

* Verified sharing *from* a Linux computer: capture there is experimental
  (`MUKIRAFLOW_CAPTURE=portal`) and has not been run yet.
* Pairing from the desktop app (pair in a terminal for now).
* Image and file clipboard (text only), and dragging files across the screen edge.
* Signed installers and automatic updates. Releases are unsigned binaries.

See the roadmap below.

## Install

Download the agent from [Releases](https://github.com/Mukira56/MukiraFlow/releases) and follow
[docs/INSTALL.md](docs/INSTALL.md). It covers requirements, Windows, Linux, pairing, and steps for
Claude Code.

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
[Development](docs/DEVELOPMENT.md) · [Releasing](docs/RELEASING.md) · [Environment report](docs/ENVIRONMENT_REPORT.md) ·
[Decisions](docs/adr/) · [Changelog](CHANGELOG.md)

## Roadmap

| Milestone | Scope | State |
|---|---|---|
| 0 | Environment discovery | done (Windows and Parrot probe) |
| 1 | Foundation | done |
| 2 | Identity, pairing, QUIC, agent IPC | done (pairing in the desktop app pending) |
| 3 | Input capture and injection | Linux injection done (hardware-verified); Windows capture/injection built, untested on hardware; Linux capture pending |
| 4 | Screen topology and edge switching | done: place neighbours left/right/above/below (CLI or the Desk view); the pointer crosses at that edge |
| 5 | Clipboard | text done (follows the pointer); images and files later |
| 6 | File transfer | `send <device> <file>` done; drag-and-drop is M7 |
| 7 | Drag and drop | files dropped on a computer in the desktop app are sent to it; dragging across the screen edge itself is not done yet |
| 8 | Multi-device layouts | |
| 9 | Hardening, installers, updates | |
