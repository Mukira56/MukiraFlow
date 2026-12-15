# MukiraFlow Network Protocol

**Version:** 1.0 (`mf_protocol::version::CURRENT`)

Messages, encoding, version negotiation and size limits: `crates/protocol`.
Transport, pairing and trust: `crates/network` (Milestone 2).

## Transport (implemented)

* QUIC (RFC 9000) via `quinn`, TLS 1.3 only via `rustls` with the
  `aws-lc-rs` provider. Key exchange prefers hybrid post-quantum
  X25519MLKEM768 (ADR-0005).
* **0-RTT is disabled** on both sides (`max_early_data_size = 0`,
  `enable_early_data = false`, asserted by a test), because 0-RTT data can be
  replayed.
* **Mutual authentication.** Each device presents a self-signed certificate
  over its long-term Ed25519 key; client certificates are mandatory. The
  verifiers check only that the peer holds the key (the TLS 1.3
  CertificateVerify signature). Its identity is the SHA-256 of the
  certificate's SubjectPublicKeyInfo (the *fingerprint*, shown as
  `3fa2-91c0-7d1e-b604`).
* **Trust check right after the handshake.** In a normal session, a key
  that is not paired, or is revoked, gets an immediate QUIC close with
  application code 1 before any protocol message is read.
* **ALPN** separates the two kinds of connection: `mukiraflow/1` (sessions)
  and `mukiraflow-pair/1` (pairing). A server in one mode closes a connection
  in the other mode with code 2.
* Default UDP port: 47800 (`[network] port`). Keep-alive 500 ms, idle
  timeout 5 s, initial RTT estimate 10 ms (LAN).
* Discovery (mDNS/DNS-SD `_mukiraflow._udp.local.`, implemented): while
  `run` or `pair --listen` is active, the agent announces instance
  `<device name> [<first 8 hex of fingerprint>]` on its port, with TXT
  `fp=<64 hex>`, `v=1` (protocol major) and `name=<device name>`. An
  announcement is a hint only: a paired device announced on the LAN is
  dialled at the announced address (it wins over the stored one), and the
  handshake must still prove the announced key. `[network] discovery =
  false` turns announcing and browsing off.

### Close codes

| Code | Meaning |
|---|---|
| 0 | normal |
| 1 | untrusted: not paired, or revoked |
| 2 | protocol violation, wrong mode or handshake timeout (5 s) |
| 3 | no common protocol version |
| 4 | pairing rejected by the user |

## Channels

| Channel | QUIC primitive | Max payload | Messages |
|---|---|---|---|
| control | bidirectional stream 0 | 64 KiB | `ControlMessage` |
| input | unidirectional stream, controller → receiver, kind byte `0x01` | 64 B | `InputFrame` |
| motion | datagrams | 64 B | `MotionDatagram` |
| clipboard | one unidirectional stream per item, kind byte `0x02`, lowest priority | 8 MiB | format byte (`0` = UTF-8 text), then the content until FIN |
| files | one **bidirectional** stream per file, kind byte `0x03`, lowest priority | `[files] max_mb` (default 4096 MiB) | sender: `size u64 LE`, `name_len u16 LE`, UTF-8 name (≤ 255 B), then exactly `size` bytes, FIN. Receiver: status byte (`0` stored, `1` failed, `2` refused) + reason, FIN, sent only after the file is synced and renamed |

Every unidirectional stream starts with one *stream kind* byte so that
later milestones can add clipboard and file streams. An unknown kind is a
protocol error. The input stream is scheduled at the highest priority.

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

## Pairing

Uses ALPN `mukiraflow-pair/1`, then the same Hello handshake. Both devices
then display a 6-digit code:

```
code = LE_u64(TLS-Exporter("EXPORTER-mukiraflow-pairing-sas-v1",
                           context = min(fpA,fpB) ‖ max(fpA,fpB), 8 bytes)) mod 10^6
```

The exporter secret depends on the whole handshake transcript, including
both certificates, so a man in the middle (who must run two handshakes)
produces different codes on the two devices. After its user confirms, each
side sends `PairingConfirmed` (or `PairingRejected`). A device records the
peer **only after sending and receiving `PairingConfirmed`**.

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
6 `Heartbeat{sent_micros}` · 7 `HeartbeatAck{echoed_micros}` · 8 `Goodbye` ·
9 `PairingConfirmed` · 10 `PairingRejected` · 11 `Screen(Rect)`

`Screen(Rect{x, y, w, h})` is sent by each side right after the handshake:
the sender's desktop bounding box in its own injection coordinates
(Windows: physical pixels of the virtual screen; Linux: compositor logical
pixels). The controller maps positions onto it and never crosses to a peer
whose screen it has not received. Validation: `1 ≤ w, h ≤ 65536`,
`|x|, |y| ≤ 65536`.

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
