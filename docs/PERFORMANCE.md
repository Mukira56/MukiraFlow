# MukiraFlow Performance

## Targets

| Metric | Target | How it will be measured |
|---|---|---|
| Mouse transport latency | P99 < 10 ms on healthy Wi-Fi | Capture timestamp vs. injection timestamp, with clock offset estimated from heartbeat RTT (M3) |
| Keyboard latency | as low as practical; P99 reported | same |
| Idle CPU (agent) | < 1 % | OS counters over 10 min idle (M3+) |
| Idle memory (agent) | < 100 MB | working set / RSS (M3+) |
| Recovery after Wi-Fi drop | measured, reported | scripted interface toggle (M2+) |

Results are reported as P50/P95/P99/P99.9 and max, never as averages alone.

## Instrumentation (implemented)

`mf_diagnostics::LatencyHistogram`: lock-free, fixed memory (5.5 KiB), exact
below 64 µs and within +3.2 % above that. Its `record()` performs only
relaxed atomic operations, so it is safe to call on the input thread.

## Measured results

### Real use, both directions (2026-12-16)

Two real laptops on 2.4 GHz Wi-Fi: Parrot (i5-6300U, KDE Plasma 6.3 Wayland,
Wi-Fi power saving on, signal −19 dBm) and Windows 11 (1366×768). The owner
moved the pointer and typed in both directions for about 2 minutes. Figures
are from `mukiraflow-agent stats` on Parrot. The Windows agent was
preview.2 without the stats build, so its own processing time is not
included.

| Milliseconds | Count | p50 | p95 | p99 | max |
|---|---|---|---|---|---|
| Parrot: captured → sent (controlling Windows) | 1262 | 0.01 | 0.03 | 0.04 | 0.08 |
| Parrot: arrived → injected (controlled by Windows) | 1204 | 0.08 | 0.13 | 0.17 | 0.29 |
| Round trip Parrot ↔ Windows (heartbeats) | 360 | 6.14 | 10.49 | 15.62 | 68.90 |

| Packets | |
|---|---|
| Sent by Parrot | 1058 motion, 208 keys/buttons/wheel |
| Received by Parrot | 1008 motion (none out of date), 196 keys/buttons/wheel |
| Lost (from sequence gaps) | 0 of 1204 |

Agent resources over the 325 s run, active parts included: 1.07 s of CPU
time (0.33 % of one core on average) and 15.9 MB resident memory.

**Reading.** The agent's own work is under 0.2 ms per event in each
direction. The network is the cost. Taking half the round trip as the
one-way time, it is about 3 ms at p50 and 8 ms at p99, with rare spikes up
to about 35 ms. That puts the end-to-end estimate at **about 3 ms typical
and 8 ms at p99**. This excludes the operating system's own input and
display pipeline, which this tool cannot see.

Since 97 % or more of the latency is Wi-Fi, optimizing agent code further
cannot be felt. The spikes are the target.

**Wi-Fi power saving on Parrot.** Second run, same test, with power saving
turned off for the connection (`nmcli connection modify <name>
802-11-wireless.powersave 2`, then reconnect). It lasted 308 s and was
mostly typing.

| Milliseconds | Count | p50 | p95 | p99 | max |
|---|---|---|---|---|---|
| Parrot: captured → sent | 2133 | 0.01 | 0.02 | 0.03 | 0.05 |
| Parrot: arrived → injected | 3584 | 0.06 | 0.15 | 0.19 | 0.57 |
| Round trip, power saving **on** (run 1) | 360 | 6.14 | 10.49 | 15.62 | 68.90 |
| Round trip, power saving **off** (run 2) | 418 | 6.53 | 13.82 | 17.92 | 18.43 |

Packets: 0 lost of 3585. Agent: 1.89 s of CPU time over 308 s (0.6 % of one
core, mostly key traffic), 15.8 MB resident.

**Reading.** The worst spike fell from 68.9 ms to 18.4 ms. The median and
p99 did not improve, and p95 was slightly worse. That is one run each, with a
different mix of motion and typing, so the only safe conclusion is that
power saving on Parrot's card can cause the rare long stalls. It is not the
source of the typical 6 ms. The Windows laptop's Wi-Fi power settings are
the other half of the round trip and have not been tested.

### Transport (Parrot machine, i5-6300U, Linux 7.2, release build, loopback)

Measured 2026-12-15 with `mukiraflow-agent ping 127.0.0.1:<port> 30`
against a `run` agent in a second process. This is the authenticated
control-stream round trip (encode, QUIC/TLS, decode, reply), not input
latency, and loopback has no radio.

| | min | avg | p99 | max |
|---|---|---|---|---|
| Heartbeat RTT | 0.27 ms | 0.80 ms | 1.64 ms | 1.64 ms |
| Connection setup (QUIC + Hello) | ~2 ms | | | |

Connection setup was 155–266 ms before a fix: aws-lc seeds its random
generator from CPU-jitter entropy on the first draw in a process
(80–90 ms, measured), and that landed inside the first handshake on *both*
sides. `Endpoint::bind` now draws once up front.

### Micro-benchmarks

Benchmarks: `cargo bench -p mf-protocol` and `cargo bench -p mf-diagnostics`.

The numbers below come from the development laptop (Intel Core i5-6300U,
2 cores / 4 threads, 2.4 GHz, Windows 11 22H2), with release profile and
criterion defaults. They are micro-benchmarks of single operations, not
end-to-end latency.

Measured 2026-12-15 (criterion, `--warm-up-time 1 --measurement-time 3`;
values are the criterion median estimate):

| Benchmark | Median | Notes |
|---|---|---|
| motion datagram, postcard encode | 60 ns | First run gave 310 ns with a wide interval (263–367 ns). A rerun with a longer warm-up gave 56–63 ns. The first run is treated as frequency-scaling noise on this laptop. |
| motion datagram, postcard decode | 21–30 ns | across both runs |
| motion datagram, fixed 16 B encode | 1.3 ns | alternative layout (not used) |
| motion datagram, fixed 16 B decode | 5.9 ns | alternative layout (not used) |
| input frame encode (into reused `Vec`) | 41 ns | |
| input frame decode | 15 ns | |
| histogram `record` | 22 ns | 3 relaxed atomic RMWs |
| histogram `snapshot` | 1.65 µs | 704 buckets; called by the UI, not the hot path |

Encoded size of a typical motion datagram: **postcard 8 B vs fixed 16 B.**

**Conclusion (ADR-0003).** The fixed layout encodes about 45× faster in
absolute terms, but the whole postcard encode and decode cycle is about
0.08 µs, roughly 0.001 % of the 10 ms latency budget. postcard is half the
size on the wire and fully validated against hostile input. postcard stays.
We will revisit only if end-to-end profiling in M3 shows serialization in the
top costs.

## Policy

* Optimize only what is measured. Every optimization PR includes
  before/after benchmark output.
* No CPU affinity, real-time priority or busy-polling without measurements
  showing a P99 benefit on real hardware.
