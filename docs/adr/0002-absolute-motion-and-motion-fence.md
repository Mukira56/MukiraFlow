# ADR-0002: Absolute motion datagrams with a sequence fence

Status: accepted (implemented in `mf-input-core`)

## Context
Motion datagrams can be lost or reordered. Clicks travel on a different,
reliable channel.

## Decision
* The controller sends absolute positions in the receiver's coordinate space.
  The receiver applies only datagrams newer than the last one it applied.
* Input frames and datagrams share one per-epoch sequence counter.
* Button events carry their position, and they advance a *motion fence*: no
  datagram older than the button event can move the cursor afterwards.

## Rejected
* **Relative deltas over datagrams.** Each lost packet causes permanent
  drift.
* **Motion on the reliable stream.** A lost packet stalls all input until
  retransmission, which on Wi-Fi can take tens of milliseconds.

## Consequences
The controller must know the receiver's screen topology, which is
exchanged in M4. Applications on the receiver that need raw relative motion
(games with pointer lock) are not served by this model. That would need a
protocol extension, which will be evaluated if a user asks for it.
