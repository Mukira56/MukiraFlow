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

## 2. Parrot OS machine (probed 2026-12-15)

Collected on the Parrot machine itself, inside the graphical session, with
the CI-built static agent from run 49434361896
(`mukiraflow-agent probe`, exit code 2 because blockers were found) plus
read-only checks of the desktop and portal versions.

| Item | Finding |
|---|---|
| OS | Parrot Security 7.5 (echo), kernel 7.2.11+parrot7.1-amd64, x86_64 |
| CPU / RAM | 4 threads / 7.6 GB |
| Display server | **Wayland** (`XDG_SESSION_TYPE=wayland`, `WAYLAND_DISPLAY=wayland-0`; XWayland on `:0`) |
| Desktop | **KDE Plasma 6.3.6**, KWin 6.3.6 |
| Network | Wi-Fi (`wlp2s0`) up, IPv4 /24; wired interface down |
| Root | no (desktop user) |
| `input` group | **not a member** |
| `/dev/uinput` | exists, `crw------- root root`: **permission denied** at probe time. Fixed the same day with the `uaccess` udev rule (BUILDING_LINUX.md); now writable by the logged-in user through an ACL. |
| Event devices | all `root:input 0660`, so all **permission denied**. Keyboard: `event0` (AT Translated Set 2). Pointers: `event4` (PS/2 mouse), `event5` (Synaptics touchpad), `event19` (USB optical mouse) |
| Clipboard tools | `xclip` only. **No `wl-clipboard`**, so native Wayland clients are not reachable through command-line tools |
| Portals | `xdg-desktop-portal` 1.20.3 with `xdg-desktop-portal-kde` 6.3.5. The session bus exposes **`org.freedesktop.portal.InputCapture`** and **`org.freedesktop.portal.RemoteDesktop`** |
| libei | `libeis1` 1.3.901 installed (used by KWin) |
| Rust (system) | Debian `cargo` 1.85.1, below the workspace MSRV 1.92; building on Parrot needs rustup |
| Node.js (system) | 20.19.2 (BUILDING_LINUX.md asks for 22+) |

Probe findings:

* **[Blocker] `linux.uinput.no_access`**: remote input cannot be injected.
* **[Blocker] `linux.evdev.no_keyboard`**: no readable keyboard device.
* **[Blocker] `linux.evdev.no_pointer`**: no readable pointing device.
* [Info] `linux.wayland`: Wayland session; no compositor validated yet.

All three blockers are the expected default and are resolved by the
one-time udev rule and group setup in `BUILDING_LINUX.md`. That setup is a
deliberate user action and has **not** been applied.

**Consequence for the plan.** The earlier expectation (Parrot 7 moved to
KDE Plasma on Wayland) is confirmed. Because KDE 6.3 exposes the
InputCapture and RemoteDesktop portals and ships libei, the portal/libei
route for edge detection and injection is available on this machine and
should be evaluated in M3/M4 before committing to evdev-only pointer
integration. Clipboard on Wayland needs a native backend (data-control
protocol or `wl-clipboard`); `xclip` only reaches XWayland clients.

## 3. Feasibility by subsystem

| Subsystem | Feasible? | Notes |
|---|---|---|
| Windows capture (LL hooks) | Yes | Needs a message-loop thread. Hook callbacks must return quickly, because Windows drops hooks that exceed `LowLevelHooksTimeout`. Our callback only enqueues. |
| Windows injection (SendInput) | Yes, with limits | UIPI blocks elevated windows and the secure desktop at Medium integrity. Fix in M9 with `uiAccess` or a SYSTEM helper. |
| Linux capture (evdev + EVIOCGRAB) | Yes | Needs read access to event devices (the `input` group). Works on X11 and Wayland. |
| Linux injection (uinput) | Yes | Needs `/dev/uinput` write access via a udev rule. Kernel level, so compositor-independent. |
| Edge detection on Wayland | **Risk** | Clients cannot read the global pointer position. Options: integrate evdev deltas ourselves (accel mismatch), use the libei/InputCapture portal (compositor-dependent), or a compositor extension. Must be validated on the real Parrot session in M3/M4. Parrot runs KDE 6.3 Wayland, which exposes the InputCapture portal (section 2). |
| QUIC over Wi-Fi | Yes | quinn supports datagrams. The Private network profile allows a scoped firewall rule. Wi-Fi power-save adds 1–100 ms of jitter, to be measured in M2. |
| mDNS discovery | Yes | Multicast UDP 5353; needs a firewall allowance on Windows. Manual address entry as a fallback. |
| Clipboard | Yes | Win32 clipboard listener; on Linux, X11 selections or the `wlr-data-control` / `ext-data-control` protocol on Wayland (compositor-dependent). |

## 4. Blockers and risks

1. **Parrot runtime behaviour is still unverified.** The environment is now
   probed (section 2), but nothing has been built or run there beyond the
   probe, and the device-access udev setup is not applied. The build is
   verified on Ubuntu CI.
2. **Wayland edge detection** (above). This is the biggest technical risk.
3. **UIPI / secure desktop** on Windows: a known limitation until M9.
4. **Slow dev CPU** (i5-6300U): clean builds take a long time. CI is the
   build of record.
5. **Linux device permissions** need a deliberate one-time setup by the user.

## 5. Recommended sequence

M1 foundation (this) → M2 identity, pairing and QUIC with the agent IPC →
M3 Windows backends first (local hardware available), then Linux backends
validated against the Parrot probe results → M4 topology and edges → M5+.
