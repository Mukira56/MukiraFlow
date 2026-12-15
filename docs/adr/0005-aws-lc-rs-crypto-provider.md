# ADR-0005: aws-lc-rs as the TLS crypto provider

Status: accepted (Milestone 2)

## Context
rustls needs a crypto provider. The two choices are `ring` and `aws-lc-rs`.
rustls 0.23.48 deprecated `ring::default_provider()` because ring has no
post-quantum key exchange. The keyboard stream carries passwords. Someone
who records Wi-Fi traffic today could decrypt it later if classical key
exchange is broken.

## Decision
Use `aws-lc-rs` with rustls's `prefer-post-quantum` feature, so the hybrid
X25519MLKEM768 key exchange is offered first. Device keys stay Ed25519.

## Consequences
* aws-lc is C and assembly built by `aws-lc-sys`. It builds without cmake
  on Linux (checked on Parrot). Windows MSVC and the static musl agent are
  checked by CI.
* aws-lc seeds its RNG from CPU-jitter entropy on the first draw in a
  process, which takes 80–90 ms on the i5-6300U. `Endpoint::bind` draws once
  so that this cost never falls inside a handshake (PERFORMANCE.md).
* The hybrid key share makes the ClientHello larger (~1.2 KB more). This
  happens once per connection and does not affect input latency.
