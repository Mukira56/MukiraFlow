# MukiraFlow technical audit — 2026-12-16

Stage 1 of the performance and quality directive. This document records what
the code does today, what was measured, and what to change, in priority order.
Nothing here has been changed yet. Every number below was measured on real
hardware on the date above. Anything not measured is marked **not measured**.

Hardware: Parrot laptop (Intel i5-6300U, 2 cores / 4 threads, 7.6 GiB, KDE
Plasma 6.3 Wayland, 1829×1029 logical) and a Windows 11 laptop (1366×768),
on the same Wi-Fi network.

## 1. Architecture as built

```
capture thread ──try_send──▶ cap queue (1024) ──▶ forwarder ──▶ engine queue (1024)
 (WH_*_LL hooks /                                                   │
  InputCapture portal + libei)                                      ▼
                                                     engine task (single owner of all
                                                     input state: Ownership, ControlledSide,
                                                     RemoteCursor, held keys)
                                                        │ motion: QUIC datagram, sent at once
                                                        │ keys/buttons/wheel: per-peer queue (512)
                                                        ▼        ──▶ one ordered QUIC stream
                                                     QUIC (quinn, TLS 1.3, pinned keys)
                                                        ▼
remote: datagram/stream readers ──▶ engine queue ──▶ ControlledSide filter (peer, epoch, seq)
                                                  ──▶ injector (SendInput / uinput)
```

* One agent process per machine. The desktop app is only an IPC client and
  is never on the input path.
* The engine is a single task fed by one bounded channel, so there are no
  locks on the input path.
* Motion goes as lossy QUIC datagrams of 8 bytes (postcard). Keys, buttons
  and wheel go on one reliable ordered stream. A button event carries its
  position and fences older motion, so a click lands where it was made.
* Receivers track every injected key and button and release them on revoke,
  disconnect, a newer grant or a 1 s watchdog. Heartbeats run every 250 ms
  while controlling.
* Clipboard (text) is sent only at handoff, deduplicated by hash, on a
  low-priority stream and on blocking threads.
* Files go one per stream, in 256 KiB chunks written straight to disk, under
  an exclusive `.part` name that is renamed only when complete.

The design matches `docs/ARCHITECTURE.md` with one documented difference: the
"latest-value cell" for motion on the sending side does not exist. Each
captured motion event is sent as its own datagram straight away (§4.1).

## 2. Measured baseline

### 2.1 Parrot agent, connected to Windows, idle (60 s sample)

| Metric | Value |
|---|---|
| CPU | 0.083 % of one core |
| Resident memory | 13.1 MB (peak 15.3 MB) |
| Threads | 6 |
| Open file descriptors | 27 |
| UDP packets, whole system | 3.0 in / 3.1 out per second |
| Control round trip over Wi-Fi | 2.5–9.4 ms (three status readings) |

The targets in `docs/PERFORMANCE.md` are under 1 % CPU and under 100 MB.
Both are met with a wide margin.

### 2.2 Agent startup (from log timestamps)

| Mode | Process start → control socket ready |
|---|---|
| Sharing off (`MUKIRAFLOW_CAPTURE` unset, preview.2 default) | 0.24 s |
| Portal capture on | **3.41 s**: 3.37 s of it waiting for the portal session |

Later starts measured 12 s and 39 s for the portal alone. Its startup time
varies widely on KDE. Since R2 the agent serves within 0.5 s regardless.

### 2.3 Loopback and micro-benchmarks

These were measured earlier (2026-12-15) and are recorded in
`docs/PERFORMANCE.md`:
* loopback control round trip: p99 1.64 ms;
* connection setup: about 2 ms;
* motion encode 60 ns, decode 21–30 ns.

### 2.4 Not measured yet

* End-to-end input latency: measured from Parrot's side in Stage 2. See
  `docs/PERFORMANCE.md`, "Real use, both directions".
* Anything on the Windows machine: idle cost, hook cost, injection cost.
* Weak Wi-Fi, packet loss, congestion, long sessions, more than two machines.
* The desktop app's memory and startup.

## 3. Findings: reliability (fix first)

### R1. The pointer bounces back across the edge after returning *(user-reported: "I have to shake the mouse")*

When the pointer comes back from the other machine, it is placed 3 px inside
the edge it came through (`engine.rs` `inside`, `layout::point_inside_edge`).
The edge cooldown (`EDGE_COOLDOWN`, 750 ms) is set only after a *failed*
crossing. After a normal return the edge is armed again at once, so a small
movement back toward it hands control over again. The pointer then flips
between machines until it is moved firmly inward. This happens in both
directions; it is engine logic shared by Windows and Linux.

**Fix.** After a normal return, keep that edge disarmed until the pointer has
moved a few dozen pixels inward or a short time has passed. Add a regression
test in the engine's test suite.

### R2. With portal capture on, the agent is deaf until the portal answers

`capture::start` is awaited before the engine, the listener and the control
socket start (`net.rs`). Measured: 3.4 s on every start. If the portal shows
its permission dialog and nobody answers it, this lasts up to **60 s**. For
that whole time:
* the app shows "agent not running";
* paired machines cannot connect;
* this machine cannot be controlled.

**This blocks PR #11** (portal capture on by default).

**Fix.** Start everything with capture unavailable, then hand the portal to
the engine when it is ready.

### R3. A full capture queue drops keys silently

Both capture backends use `try_send` into a 1024-slot queue, and Windows
must, because a hook must never block. When the queue is full, a key-up or
button-up can be lost, and then a key stays held on the remote machine. That
breaks the project's own rule: never drop a key or button silently. It is
unlikely (the engine drains fast), but it would happen exactly when the
machine is under load.

**Fix.** On overflow, set a flag that the engine turns into a release-all of
the session once it catches up. Add a test with a scripted full queue.

### R4. Windows: its own pointer stays visible while it controls another machine *(not yet confirmed on hardware)*

The hook parks the cursor at the centre of the screen and swallows physical
motion, but never hides it. Mouse Without Borders hides it.

**To confirm** on the Windows laptop before changing anything. The fix is
delicate: a hidden system cursor must be restored even if the agent crashes.

## 4. Findings: performance

### 4.1 One datagram per motion event (measure before changing)

The controller sends a datagram for every motion event: up to the mouse's
report rate, 125–1000 per second. On a healthy LAN that is cheap and gives
the lowest latency. On weak Wi-Fi, coalescing to the newest position per
short interval could reduce airtime and queueing. Datagrams are only 8 bytes
of payload, so packet count, not bandwidth, is what costs.

**Decision deferred** until active-path measurements exist (Stage 2).

### 4.2 The paired-device file is re-read every 2 seconds

`peers::scan_registry` loads and parses the paired-device TOML from disk
every 2 s, forever, and also on every incoming connection. It is cheap (total
idle CPU is 0.08 %), but it also means a layout change takes up to 2 s to
apply ("Takes effect within 2 seconds" in the app).

**Fix.** The `layout` IPC command tells the engine directly, so changes are
instant. The scan reloads the file only when its modification time changes.

**Done (2026-12-16):** layout changes from the app now apply at once. The
2-second re-read is kept, because its cost is not measurable (the agent idles
at 0.08 % CPU in total) and it also picks up changes made with the CLI.

### 4.3 The app polls status every 1.5 s, even when hidden

`App.tsx` `POLL_MS`. It is cheap per call, but it is pointless while the
window is minimised or hidden.

**Fix.** Pause polling while `document.hidden`, and refresh on
`visibilitychange`.

**Measured (2026-12-16).**
* The agent's side of polling: 40 polls (status and devices, as the app
  makes them) over 60 s cost 0.100 % CPU, against 0.116 % with no polling.
  That is within noise, so nothing measurable.
* The app itself, open and idle on Parrot: 1.5 % CPU over one 60 s sample
  (preview.2 AppImage), and about 460 MB resident across the app and its two
  WebKit processes.
* The changed build gave samples of 5.7 %, 9.5 %, 2.0 % and 0.7 %. Most of
  that CPU was the app's GTK process repainting while the laptop was in use,
  not script work.

This method cannot separate the effect of the polling change from
repainting caused by the user's activity. The change (no re-render when
nothing changed, no polling while hidden) is kept because it does strictly
less work, but no saving is claimed. A fair comparison needs an idle
machine, or a hidden-window measurement for both builds.

**Memory (not yet addressed).** About 460 MB is the WebKitGTK runtime, not
MukiraFlow's code. The agent, which does all the work, uses 13–16 MB. The
app can be closed without affecting sharing.

### 4.4 No problems found

* **Engine:** no allocation per event on the motion path, apart from the
  datagram's own `Bytes` copy, which quinn requires.
* **Queues:** all are bounded, with explicit policies.
* **Keep-alive:** 500 ms keep-alive and a 5 s idle timeout. That is 2 packets
  per second per peer when idle (measured system-wide: about 3 per second).
* **Clipboard:** event-driven, not polled. Unchanged text is never resent.
* **Files:** streamed, never loaded whole into memory.
* **Logging:** a non-blocking appender; hot paths log at `trace`.

## 5. Findings: features the directive asks for that are missing

| Area | Today | Missing |
|---|---|---|
| File transfer | Streamed. Integrity in transit by QUIC/TLS AEAD. Exclusive `.part` file, then rename. | End-to-end SHA-256 of the stored file; pause, resume, cancel; folders; several files as one transfer |
| Clipboard | Text, at handoff | Images, files |
| Drag and drop | Desktop app send | Dragging files across the screen edge |
| Benchmarks | Micro-benchmarks, loopback RTT | End-to-end one-way latency, loss and Wi-Fi tests, long-run soak |
| Windows | Built and linted in CI, used by the owner | Any measurement |

## 6. Security review of the proposed changes

None of the fixes above touch authentication, encryption, pairing or message
validation.
* **R2** changes only when capture starts.
* **R3** makes the failure mode safer: release instead of a stuck key.
* **R4** must restore the system cursor on every exit path, including a
  crash; otherwise it is a usability hazard.

## 7. Plan

| Stage | Work | Acceptance |
|---|---|---|
| 3a | R1 edge bounce, R2 deferred portal, R3 overflow release-all | Regression tests. On Parrot: start-to-socket ≤ 0.3 s with portal on; no bounce in 2 minutes of crossing back and forth |
| 2 | One-way latency instrumentation (sender timestamp in motion datagrams, clock offset from heartbeats); `status` shows p50/p95/p99; active CPU sampling in both directions | Real numbers in `docs/PERFORMANCE.md`, both directions |
| 4 | Decide on motion coalescing (4.1) from the Stage 2 data; layout changes applied instantly (4.2) | Before/after numbers |
| 5 | App polling pause (4.3); app memory and startup measured | Before/after numbers |
| 6 | File SHA-256, cancel, folders; then resume | Tests with interrupted transfers |
| 7 | R4 after confirming on Windows | Screenshots, both themes |

Stage 3a comes before Stage 2 because R1–R3 are correctness bugs found by
reading the code and confirmed by the user's report and the logs. They need no
benchmark to justify them, and Stage 2's measurements are more meaningful once
the pointer stops bouncing.
