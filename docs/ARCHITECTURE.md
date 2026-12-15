# MukiraFlow Architecture

Status legend: **[implemented]** exists and is tested · **[designed]** decided,
not yet built · **[open]** needs hardware evidence before deciding.

## 1. Process model

```
 ┌──────────────────────── one machine ────────────────────────┐
 │                                                             │
 │  Desktop UI (Tauri 2 + React)          mukiraflow-agent     │
 │  ─ status, pairing, settings ◀──IPC──▶ ─ owns everything    │
 │  ─ never on the input path              below this line     │
 │                                                             │
 │   ┌─────────────── agent process ──────────────────────┐    │
 │   │ input thread (native)    tokio runtime             │    │
 │   │  hook / evdev read  ──▶  bounded queue ──▶ network │◀───┼──▶ QUIC peers
 │   │  inject (SendInput/      ◀── bounded queue ◀──     │    │
 │   │          uinput)         clipboard, files, IPC     │    │
 │   └────────────────────────────────────────────────────┘    │
 └─────────────────────────────────────────────────────────────┘
```

* **Agent** — a long-running user-session process (`services/agent`). It
  owns input, network, clipboard and file transfer. It runs without the UI
  and without a terminal. **[implemented: lifecycle, config, logging, probe,
  clean shutdown]** **[designed: everything else]**
* **Desktop UI** — a separate Tauri process. Closing it never affects input
  sharing. In Milestone 1 it runs the environment probe in-process; from
  Milestone 2 it talks to the agent over local IPC (named pipe on Windows with
  an owner-only DACL, Unix socket in `$XDG_RUNTIME_DIR` with mode 0600 on
  Linux). **[implemented: shell, overview, diagnostics]**

## 2. Crates

| Path | Crate | Status | Responsibility |
|---|---|---|---|
| `crates/protocol` | `mf-protocol` | implemented | Wire messages, version negotiation, bounded framing |
| `crates/input-core` | `mf-input-core` | implemented (logic only) | Ownership state machine, receiver filtering, held-input tracking |
| `crates/config` | `mf-config` | implemented | Validated TOML config, atomic save, platform paths |
| `crates/diagnostics` | `mf-diagnostics` | implemented | Structured logging, lock-free latency histograms |
| `crates/network` | `mf-network` | implemented | Device identity, pinned-key QUIC, pairing (SAS), device registry |
| `platform` | `mf-platform` | implemented (probe only) | OS integration. M1: read-only environment probe |
| `services/agent` | `mukiraflow-agent` | implemented (lifecycle, networking CLI) | Background agent binary |
| `apps/desktop/src-tauri` | `mukiraflow-desktop` | implemented | Desktop app: Desk plan, device list, layout, revoke, take back control (talks to the agent over `mf-ipc`); design in `apps/desktop/DESIGN.md` |
| `crates/ipc` | `mf-ipc` | implemented | Local control interface shared by agent, CLI and app (no network/crypto dependencies) |

Planned crates are added when their milestone starts, not before: `screen` (topology and mapping, M4), `clipboard` (M5),
`transfer` (M6). Empty crates would be placeholders, which the project rules
forbid.

The directive suggested separate `windows-agent` and `linux-agent` services
and several more crates. I kept **one agent binary** with platform code
isolated in `mf-platform` behind `cfg(target_os)`. Two agents would duplicate
the whole orchestration layer, the part that most needs to behave the same on
both systems. Platform differences stay inside the platform crate's backends.

## 3. Critical input path

This is the part of the product that matters most. The design below was
chosen in the architecture review (§5). The pure-logic core is implemented
and tested. The OS backends and the transport are Milestones 2–3.

### 3.1 Controller side (machine with the physical devices)

1. **Capture** — on a dedicated native thread. On Windows that is a thread
   with a message loop running `WH_MOUSE_LL` / `WH_KEYBOARD_LL`. On Linux it
   is a thread reading the evdev devices. While remote control is active the
   devices are grabbed with `EVIOCGRAB` and the events are re-emitted locally
   through uinput when control is local. **[designed]**
2. **Route** — one call per event to `Ownership::route()`, which returns
   `Local` or `Remote{peer, epoch}`. It copies two words and takes no lock
   or allocation. **[implemented]**
3. **Translate** — local coordinates go into the receiver's virtual-desktop
   space. Keys go to USB HID usages. **[implemented: `mf_input_core::keymap`,
   `mf_input_core::layout`]**
4. **Enqueue** — motion goes into a 1-slot *latest-value* cell, so a slow
   network sees only the newest position. Coalescing is lossless for
   absolute motion. Keys, buttons and wheel go into a bounded FIFO that is
   never coalesced. If that FIFO is full, the session is ended with a
   release-all; events are never silently dropped. **[designed]**
5. **Send** — motion is sent as a QUIC datagram. Critical events go on one
   ordered QUIC stream. **[implemented]**

### 3.2 Receiver side

1. Datagrams and stream frames are decoded with hard size limits and
   rejected if they are oversized or carry trailing bytes. **[implemented]**
2. `ControlledSide::on_motion` / `on_input` filter by peer, epoch and
   sequence number, then update the held-input set. **[implemented]**
3. Events are injected with `SendInput` (Windows) or a uinput virtual device
   (Linux). **[implemented: uinput (verified on KDE Wayland); SendInput
   (compiled and linted in CI, not yet run on Windows)]**

### 3.3 Ordering between the lossy and reliable channels

Both channels share one per-epoch sequence counter. Button events carry the
pointer position. A click moves the cursor to that position and then
*fences* motion: any datagram with a lower sequence number is discarded. A
late datagram can therefore never drag the cursor back during a drag, and a
click always lands where the user clicked, even if the last motion datagram
was lost. Covered by the test `click_fences_older_motion`.

### 3.4 Ownership state machine

States: `Disconnected`, `LocalControl`, `TransitionPending`, `RemoteControl`,
`Recovering`. See the diagram in `crates/input-core/src/ownership.rs`. Key
properties, each covered by unit tests and a property test over arbitrary
event sequences:

* **Single owner.** Capture is on if and only if the route is `Remote`.
* **No input black hole.** Input stays local during `TransitionPending`.
  Control moves only after `GrantAccepted` arrives for the same epoch.
  Acceptances that arrive late or carry the wrong epoch are answered with
  `Revoke`.
* **Immediate local recovery.** `PeerLost` emits `StopCapture` at once.
  `Recovering` only remembers to send `ReleaseAll` if the peer reconnects.
* **Emergency.** `on_emergency()` returns local routing from *every* state.

### 3.5 Stuck-input guarantee (receiver)

The receiver tracks every key and button it injected in a 33-byte bitset. It
releases all of them in a safe order (buttons, then ordinary keys, then
modifiers last) when any of the following happens:

* it receives `Revoke` or `ReleaseAll`;
* the connection is lost;
* a newer grant replaces the session;
* the **watchdog** expires after `watchdog_timeout` (default 1 s) with no
  traffic. Heartbeats arrive every 250 ms, and config validation enforces
  watchdog ≥ 3 × heartbeat.

The property test `drain_releases_everything_held` checks this against
arbitrary key sequences.

## 4. Threading rules

* No blocking I/O, locks held across I/O, or allocation on the capture or
  inject threads.
* All cross-thread queues are bounded. Motion uses latest-value semantics.
  Critical events use a FIFO that applies backpressure by ending the session
  safely.
* Logging from hot paths goes through a non-blocking, lossy appender.
  Formatting still costs CPU, so hot-path logging stays at `trace` level.
* No CPU-affinity or priority tuning without benchmark evidence.

## 5. Architecture review (performance first)

Decisions are recorded in `docs/adr/`. Summary:

| Question | Chosen | Rejected and why |
|---|---|---|
| Transport | QUIC (quinn + rustls): datagrams for motion, one ordered stream for critical input, separate streams for control, clipboard and files | **Raw UDP + custom crypto**: we would have to write our own handshake, replay protection and congestion handling, which is high security risk for under 1 ms gain. **TCP+TLS**: head-of-line blocking delays every key behind lost motion packets. **WebRTC**: heavy, and built for media. |
| Motion encoding | Absolute position in the receiver's space, as a datagram | **Relative deltas over datagrams**: a lost packet leaves permanent cursor drift. **Relative over a reliable stream**: retransmission stalls on Wi-Fi loss. |
| Serialization | postcard (varint, serde) with golden-byte tests | **Hand-rolled fixed layout**: benchmarked in `crates/protocol/benches/codec.rs`; see PERFORMANCE.md for results. **protobuf/flatbuffers**: extra toolchain and larger messages, with no gain at this message size. **JSON**: 5–10× larger. |
| Key identity | USB HID usage (page 0x07) | **Windows VK / X keysyms**: these depend on layout, and with them a mismatched layout produces the wrong characters. **Raw scan codes**: platform-specific. |
| Queue between threads | Bounded std/tokio channels plus a latest-value cell | **Lock-free ring (crossbeam/rtrb)**: adopt only if profiling shows channel overhead matters. At ~1000 events/s the channel cost is nanoseconds against a millisecond-scale network budget. |
| Linux capture | evdev with `EVIOCGRAB` and a uinput passthrough | **X11 XInput2 / XTest**: X11 only. **Wayland protocols**: no portable global-capture protocol exists. **libei/InputCapture portal**: promising but compositor support varies; **[open]**, evaluate on Parrot's actual session. |
| Windows capture | `WH_*_LL` hooks on a dedicated thread | **Raw Input**: cannot suppress local delivery, which is needed to "move" input to the remote. **Interception driver**: kernel driver, signing burden, and a security risk. |
| Agent count | One cross-platform agent | Separate per-OS agents duplicate the orchestration logic. |

Open questions that need hardware measurement (M3): whether the input thread
should raise its priority; whether Windows LL-hook timeouts
(`LowLevelHooksTimeout`) are ever hit under load; and the latency of uinput
injection on Parrot's kernel.

## 6. Platform constraints

* **Windows UIPI.** `SendInput` cannot inject into windows of higher
  integrity, so a Medium-integrity agent cannot type into elevated apps, UAC
  prompts or the lock screen. Mouse Without Borders gets around this with a
  SYSTEM service. Options for M9 are a signed binary with `uiAccess=true`
  installed under Program Files, or a minimal SYSTEM service that handles
  only secure-desktop injection.
* **Wayland.** Clients cannot read the global cursor position or inject
  input. MukiraFlow works below the compositor through evdev and uinput,
  which needs device access granted by udev rules, never root. Edge
  detection has to integrate evdev motion itself, including pointer
  acceleration, and that can drift from the compositor's own cursor. This is
  the largest technical risk; see `docs/ENVIRONMENT_REPORT.md`.
* **Linux privileges.** The agent runs as the desktop user. Access to
  `/dev/uinput` and `/dev/input/event*` is granted through a udev rule and a
  dedicated group. Installing that rule is a deliberate user action and is
  documented, never automatic.
