# ADR-0001: QUIC transport with split reliable and unreliable channels

Status: accepted (implementation in M2)

## Context
Input must reach the peer in well under 10 ms over Wi-Fi, which loses and
reorders packets. Key and button transitions must never be lost. Pointer
motion is high-rate, and only the newest position matters.

## Decision
Use QUIC (quinn + rustls). Motion travels as datagrams. Keys, buttons and
wheel travel on one ordered unidirectional stream. Control, clipboard and
file data each get their own streams, so bulk transfers never block input
(QUIC streams avoid head-of-line blocking between each other).

## Rejected
* **TCP + TLS.** A single byte stream: one lost motion packet delays every
  following key event until it is retransmitted.
* **Raw UDP with custom encryption.** It means designing our own handshake,
  authentication and replay protection. The latency saving over QUIC
  datagrams is negligible, and the security risk is high.
* **WebRTC data channels.** A large dependency built for browser media, with
  no benefit on a LAN.

## Consequences
Every channel is encrypted with TLS 1.3. 0-RTT must be disabled. The
protocol needs explicit cross-channel ordering, covered in ADR-0002.
