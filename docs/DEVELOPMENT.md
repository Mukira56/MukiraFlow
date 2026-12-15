# Development

## Layout

```
apps/desktop/          Tauri 2 + React UI (src/ = frontend, src-tauri/ = Rust shell)
crates/protocol/       wire protocol
crates/input-core/     ownership state machine, held-input tracking
crates/config/         configuration
crates/diagnostics/    logging, latency histograms
platform/              OS integration (M1: environment probe)
services/agent/        background agent binary
docs/                  architecture, protocol, security, ADRs
```

## Toolchain

Minimum Rust version is **1.92**, declared as `rust-version` in the
workspace. Cargo's resolver picks dependency versions compatible with that
value. Declaring an older MSRV silently held `tauri` at 2.11 while the npm
packages were at 2.13, and `tauri build` refuses to run with that mismatch.
Keep the npm `@tauri-apps/*` and Rust `tauri` versions on the same minor
release.

## Rules

* `cargo fmt`, `clippy -D warnings`, and `cargo test` must pass, and so must
  frontend lint and build. CI enforces all of them.
* Never use `unwrap()` outside tests (clippy warns, and CI denies warnings).
* Every `unsafe` block needs a `// SAFETY:` comment (`undocumented_unsafe_blocks = deny`).
* `todo!()` and `unimplemented!()` are denied: nothing on a production path
  may be a placeholder.
* Wire format changes follow the append-only rules in `NETWORK_PROTOCOL.md`.
* Never log keystrokes, clipboard contents or file contents.
* Every new cross-thread channel must be bounded, with its overflow
  behaviour documented.

## Commit style

`area: imperative summary`, for example `input-core: fence motion behind
positioned clicks`. Update `CHANGELOG.md` under *Unreleased*.
