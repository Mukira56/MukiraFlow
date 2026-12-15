# MukiraFlow Network Protocol

**Version:** 1.0 (`mf_protocol::version::CURRENT`)

Implemented in `crates/protocol`: the message definitions, the
encoding, version negotiation and the size limits. The QUIC transport that
carries these messages is Milestone 2 and does not exist yet.

## Transport (Milestone 2, designed)

* QUIC (RFC 9000) via `quinn`, TLS 1.3 via `rustls`.
* **0-RTT is disabled**, because 0-RTT data can be replayed. The 1-RTT data
  QUIC protects against replay at the transport layer.
* Each device presents a self-signed certificate. Peers authenticate by
  pinning the certificate's public key, which is exchanged during pairing
  (see SECURITY_MODEL.md). Connections from unpaired keys are closed right
  after the handshake.
* Default UDP port: 47800. Discovery: mDNS/DNS-SD service
  `_mukiraflow._udp.local`.

## Channels

| Channel | QUIC primitive | Max payload | Messages |
|---|---|---|---|
| control | bidirectional stream 0 | 64 KiB | `ControlMessage` |
| input | unidirectional stream, controller → receiver | 64 B | `InputFrame` |
| motion | datagrams | 64 B | `MotionDatagram` |
| clipboard | per-transfer streams | M5 | — |
| files | per-transfer streams | M6 | — |

## Framing

* **Streams:** `u32` little-endian payload length, then the postcard
  payload. A declared length above the channel limit is rejected *before*
  any payload is buffered. The payload must decode exactly; trailing bytes
  are an error.
* **Datagrams:** a bare postcard payload, also limited and decoded exactly.

Any decode error on the control or input stream closes the connection with
a protocol error. Malformed datagrams are counted and dropped.

## Encoding

postcard 1.x: unsigned integers are varints, signed integers are
zigzag-encoded varints, enum variants are encoded by index, and struct
fields are written in declaration order.

**Compatibility rules**

1. Never reorder, remove or change the type of an existing variant or
   field.
2. Add new variants only at the end of an enum. New fields go in new
   message variants. postcard has no optional trailing fields.
3. A sender must not emit any variant newer than the negotiated version.
4. Golden-byte tests (`crates/protocol/tests/wire_format.rs`) pin the
   encoding. If one of them fails, compatibility is broken.

## Handshake

1. Both sides send `Hello { versions: VersionRange, device_name }`.
2. Each side computes `negotiate(local, peer)`, which picks the highest
   version both ranges contain. If there is none, it sends `Goodbye` and
   closes.
3. The connection initiator sends `VersionSelected(v)`. The responder checks
   it matches its own result.

## Control session

```
controller                         receiver
    │── Grant{epoch=e, entry} ───────▶│  accept if idle (or same peer, newer epoch)
    │◀──────── GrantAccepted{e} ──────│
    │══ InputFrame{e, seq…} ═════════▶│  (reliable, ordered)
    │~~ MotionDatagram{e, seq…} ~~~~~▶│  (unreliable)
    │── Heartbeat every 250 ms ──────▶│  watchdog resets
    │── Revoke{e} ───────────────────▶│  receiver releases everything held
```

* **Epoch.** Each grant gets a new epoch (`u32`, 0 is reserved). The
  receiver drops input from any other epoch.
* **Sequence.** One counter per epoch is shared by input frames and motion
  datagrams. Input frames must strictly increase. Motion datagrams must be
  newer than both the last applied motion and the last positioned button
  event (the *motion fence*).
* **Button events carry `at`.** The receiver moves the cursor there before
  pressing or releasing.
* **Rejection reasons:** `Busy` (already controlled, or controlling another
  machine), `StaleEpoch`, `NotPermitted`.

## Message reference

### ControlMessage (index: variant)
0 `Hello(Hello)` · 1 `VersionSelected(ProtocolVersion)` · 2 `Grant{epoch, entry}` ·
3 `GrantAccepted{epoch}` · 4 `GrantRejected{epoch, reason}` · 5 `Revoke{epoch}` ·
6 `Heartbeat{sent_micros}` · 7 `HeartbeatAck{echoed_micros}` · 8 `Goodbye`

### InputEvent
0 `Button{button, pressed, at}` · 1 `Wheel{dx, dy}` (1/120 detent) ·
2 `Key{usage: HID page 0x07, pressed}` · 3 `ReleaseAll`

### Validation after decoding
* `Hello.device_name`: 1–64 bytes, no control characters.
* `Key.usage`: `0x04..=0xE7`.
* `Wheel`: |dx|, |dy| ≤ 64 detents per event.

### Sizes (measured by tests)
* `MotionDatagram`: ~8 B for a typical mid-session event (epoch 12, seq ~184 000,
  1440p coordinates), at most 32 B (`datagram_roundtrip_without_allocation`).
* `InputFrame`: at most 32 B (`worst_case_input_frame_fits_limit_with_margin`).
