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
