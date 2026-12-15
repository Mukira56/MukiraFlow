# MukiraFlow Security Model

## What we protect

The keyboard stream (passwords), clipboard contents, files, and the ability
to *inject* input. Input injection is the same as full control of the user
session.

## Adversaries considered

1. **Another device on the same Wi-Fi.** It can see, send, replay and alter
   packets. This is the main threat (café, hotel or shared-office networks).
2. **A malicious paired device.** It was trusted once and later compromised.
3. **Other local users or processes on the same machine** without the
   user's privileges.

Out of scope: an attacker who already runs code as the same user. That
attacker can install a keylogger directly.

## Controls

| Threat | Control | Status |
|---|---|---|
| Eavesdropping | QUIC/TLS 1.3 on every channel, with no plaintext mode | designed (M2) |
| Unpaired device injecting input | Mutual authentication by pinned public key; unknown keys are closed after the handshake | designed (M2) |
| Pairing MITM | Explicit user confirmation on **both** devices of a 6-digit code derived from both public keys and the handshake transcript (SAS) | designed (M2) |
| Replay | 0-RTT disabled; QUIC packet protection; per-epoch sequence numbers at the application layer | sequence/epoch filtering implemented; transport M2 |
| Stale or duplicate input | Epoch + strictly increasing sequence numbers | implemented (`mf-input-core`) |
| Memory exhaustion | Per-channel size limits checked before buffering; exact decoding | implemented (`mf-protocol`) |
| Malformed input | Semantic validation (HID ranges, wheel bounds, name rules); property tests feed arbitrary bytes to the decoder | implemented |
| Stuck keys after attack or failure | Receiver-side release of everything held, plus a watchdog | implemented (logic) |
| Revoked device reconnecting | Device registry with revocation; revoked keys rejected | designed (M2) |
| Local IPC hijack | Named pipe with an owner-only DACL; Unix socket with mode 0600 in `$XDG_RUNTIME_DIR` | designed (M2) |
| Path traversal in transfers | Receiver chooses the path; names sanitized; `..`, absolute paths and reserved names rejected | designed (M6) |
| Privilege escalation (Linux) | Agent runs as the user; device access via a udev rule and group; no setuid, no root daemon | policy, documented |
| Internet exposure | Listens on the LAN; Windows firewall rule limited to the Private profile; no relays or cloud | designed (M9 installer) |

## Key storage (M2, designed)

* Each device has one long-term Ed25519 key, generated locally on first run.
* Windows: the private key is encrypted with DPAPI (user scope) and stored
  in `%LOCALAPPDATA%`.
* Linux: a file with mode 0600 under `$XDG_DATA_HOME/mukiraflow/`, plus the
  Secret Service (libsecret) when it is available.
* Private keys never go into the config file, logs or source control
  (`.gitignore` blocks `*.key`, `*.pem` and `*.p12`).

## Logging rules

The agent must never log key events, clipboard contents or file contents,
even at `trace` level. Diagnostics may record *counts* and *timings* only.
