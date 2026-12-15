# ADR-0003: postcard for wire serialization

Status: accepted

## Context
Messages are tiny (under 32 B) and frequent (up to ~1000/s per peer). The
format must be compact, fast, safe against hostile input, and able to evolve.

## Decision
postcard 1.x through serde. Compatibility comes from append-only
definitions, version negotiation, and golden-byte tests.

## Evidence
`crates/protocol/benches/codec.rs` compares postcard with a hand-rolled
fixed 16-byte layout. Results are in `docs/PERFORMANCE.md`. Both encode in
nanoseconds; network and OS costs are millisecond-scale. postcard is also
smaller on typical values (varints), and it is checked for safety under
fuzzed input.

## Rejected
* **Protobuf/FlatBuffers.** These add a code-generation toolchain and give
  no measurable benefit at this message size.
* **bincode.** Fixed-width by default, so larger messages; its 2.x API churn.
* **JSON.** 5–10× larger and slower to parse.
