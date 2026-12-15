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
| Eavesdropping | QUIC/TLS 1.3 on every channel, with no plaintext mode; hybrid post-quantum key exchange preferred | implemented (`mf-network`) |
| Unpaired device injecting input | Mutual authentication by pinned public key; unknown keys are closed after the handshake | implemented, tested over loopback QUIC |
| Pairing MITM | Explicit user confirmation on **both** devices of a 6-digit code derived from both public keys and the handshake transcript (SAS, TLS exporter) | implemented (CLI); desktop UI pending |
| Replay | 0-RTT disabled; QUIC packet protection; per-epoch sequence numbers at the application layer | implemented |
| Stale or duplicate input | Epoch + strictly increasing sequence numbers | implemented (`mf-input-core`) |
| Memory exhaustion | Per-channel size limits checked before buffering; exact decoding | implemented (`mf-protocol`) |
| Malformed input | Semantic validation (HID ranges, wheel bounds, name rules); property tests feed arbitrary bytes to the decoder | implemented |
| Stuck keys after attack or failure | Receiver-side release of everything held, plus a watchdog | implemented (logic) |
| Revoked device reconnecting | Device registry with revocation; revoked keys rejected (registry re-read per connection) | implemented |
| Local IPC hijack | Unix socket in a 0700 directory under `$XDG_RUNTIME_DIR` (ownership and mode checked at start; refuses to replace a live agent's socket). Windows: named pipe, remote clients rejected, default DACL (only owner, SYSTEM and administrators may write; a request needs write). Requests are a closed set (status, devices, layout, revoke, emergency) and limited to 4 KiB | implemented |
| LAN announcement abuse | mDNS reveals device name and key fingerprint to the LAN, nothing more; a forged announcement can only misdirect a dial, which fails the pinned-key handshake. Can be turned off (`[network] discovery = false`) | implemented |
| Clipboard leaking to other machines | Sent only to the paired machine the pointer moves to (and back to the controller when it returns), never broadcast or polled; encrypted like everything else; `[clipboard] enabled = false` keeps it local. Items over 8 MiB, non-text or invalid UTF-8 are dropped | implemented |
| Revoked device still connected | A revoked device's live sessions are closed within 2 s (next registry scan) | implemented |
| Path traversal in transfers | The receiver chooses the folder; the sender's name is reduced to a base name (both `/` and `\\` split), control and Windows-forbidden characters dropped, reserved device names (`CON`, `COM1`…) rejected; written to an exclusively created `.part` file and renamed to a name that does not exist yet, so nothing is ever overwritten or followed through a link; size checked against the announced size and `[files] max_mb`; partial files are deleted | implemented, tested with `../../etc/passwd` |
| Privilege escalation (Linux) | Agent runs as the user; device access via a udev rule and group; no setuid, no root daemon | policy, documented |
| Internet exposure | Listens on the LAN; Windows firewall rule limited to the Private profile; no relays or cloud | designed (M9 installer) |

## Key storage (implemented)

* Each device has one long-term Ed25519 key, generated locally on first run
  (`device-identity.key` in the data directory).
* Windows: PKCS#8 encrypted with DPAPI (current-user scope) under
  `%LOCALAPPDATA%`.
* Linux: PKCS#8 in a file created with mode 0600 under
  `$XDG_DATA_HOME/mukiraflow/`. A key file readable by group or others is
  refused, the way OpenSSH does. Secret Service (libsecret) storage is not
  implemented.
* Private keys never go into the config file, logs or source control
  (`.gitignore` blocks `*.key`, `*.pem` and `*.p12`).

## Logging rules

The agent must never log key events, clipboard contents or file contents,
even at `trace` level. Diagnostics may record *counts* and *timings* only.
