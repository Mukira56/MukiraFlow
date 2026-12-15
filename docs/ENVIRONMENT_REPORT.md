# Milestone 0 — Environment and Feasibility Report

Date: 2026-12-15

## 1. Development machine (inspected directly)

| Item | Finding |
|---|---|
| OS | Windows 11 Pro, version 10.0.22621 (22H2), 64-bit |
| CPU / RAM | Intel Core i5-6300U (2C/4T, 2.4 GHz) / 7.9 GB |
| Disk | 49.6 GB free on C: before toolchain install |
| Display | 1 monitor, 1920×1080 at (0,0), primary |
| Network | Intel Wireless-AC 8260, Wi-Fi 300 Mbps, IPv4 /24, profile **Private** |
| Firewall | Enabled on all profiles |
| Session privileges | Not elevated (Medium integrity) |
| WebView2 | 158.0.4370.61 (present) |
| WSL | Not installed |
| Pre-existing toolchain | Git only. **No Rust, Node, MSVC Build Tools or GitHub CLI** |
| Installed for this project | VS 2022 Build Tools (C++ workload, Win11 SDK), rustup (Rust 1.100.1 stable MSVC), Node.js LTS, GitHub CLI |
| Existing MukiraFlow code | None; repository created fresh at `C:\Users\ADMIN\MukiraFlow` |

## 2. Parrot OS machine

**Not accessible from this session.** It has not been inspected, and
nothing in this report about Parrot is measured. To collect the data,
download the static agent built by CI and run `mukiraflow-agent probe --json`
inside the Parrot graphical session (see `BUILDING_LINUX.md`). The probe
reports exactly what this milestone needs: display server, desktop,
`/dev/uinput` access, readable keyboards and pointers, `input` group
membership, root status and clipboard tools.

What we believe from the distribution's public history, not verified here:
Parrot 6.x is based on Debian 12 and ships MATE on X11 by default. Parrot 7
(Debian 13 base) is reported to have moved to KDE Plasma, which defaults to
a Wayland session. **The probe result
decides which applies.** Do not assume either.

## 3. Feasibility by subsystem

| Subsystem | Feasible? | Notes |
|---|---|---|
| Windows capture (LL hooks) | Yes | Needs a message-loop thread. Hook callbacks must return quickly, because Windows drops hooks that exceed `LowLevelHooksTimeout`. Our callback only enqueues. |
| Windows injection (SendInput) | Yes, with limits | UIPI blocks elevated windows and the secure desktop at Medium integrity. Fix in M9 with `uiAccess` or a SYSTEM helper. |
| Linux capture (evdev + EVIOCGRAB) | Yes | Needs read access to event devices (the `input` group). Works on X11 and Wayland. |
| Linux injection (uinput) | Yes | Needs `/dev/uinput` write access via a udev rule. Kernel level, so compositor-independent. |
| Edge detection on Wayland | **Risk** | Clients cannot read the global pointer position. Options: integrate evdev deltas ourselves (accel mismatch), use the libei/InputCapture portal (compositor-dependent), or a compositor extension. Must be validated on the real Parrot session in M3/M4. |
| QUIC over Wi-Fi | Yes | quinn supports datagrams. The Private network profile allows a scoped firewall rule. Wi-Fi power-save adds 1–100 ms of jitter, to be measured in M2. |
| mDNS discovery | Yes | Multicast UDP 5353; needs a firewall allowance on Windows. Manual address entry as a fallback. |
| Clipboard | Yes | Win32 clipboard listener; on Linux, X11 selections or the `wlr-data-control` / `ext-data-control` protocol on Wayland (compositor-dependent). |

## 4. Blockers and risks

1. **No access to the Parrot machine yet**, so Linux runtime behaviour is
   unverified. The build is verified on Ubuntu CI instead.
2. **Wayland edge detection** (above). This is the biggest technical risk.
3. **UIPI / secure desktop** on Windows: a known limitation until M9.
4. **Slow dev CPU** (i5-6300U): clean builds take a long time. CI is the
   build of record.
5. **Linux device permissions** need a deliberate one-time setup by the user.

## 5. Recommended sequence

M1 foundation (this) → M2 identity, pairing and QUIC with the agent IPC →
M3 Windows backends first (local hardware available), then Linux backends
validated against the Parrot probe results → M4 topology and edges → M5+.
