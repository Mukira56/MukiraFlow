# Installing MukiraFlow

MukiraFlow runs a small background program, the **agent**, on each computer, plus an optional desktop
app to manage it. Downloads are public at
[MukiraFlow-releases](https://github.com/Mukira56/MukiraFlow-releases/releases/latest), from
v0.1.0-preview.2 on. v0.1.0-preview.1 is only in the private repository.

## The easy way: the desktop app (from v0.1.0-preview.2)

The app includes the agent.

* **Windows:** run `MukiraFlow-<version>-windows-x64-setup.exe`. No administrator rights are needed.
  Then open MukiraFlow from the Start menu and choose **Start the agent**.
* **Linux:** download `MukiraFlow-<version>-linux-x86_64.AppImage`, run `chmod +x` on it, and start it.
  Choose **Start the agent**. To be controlled from another computer, do Linux step 2 below once.

Then pair the computers in **Devices** (see [Pairing](#pairing)).

**Updating:** **Check for updates** at the bottom of the app's sidebar downloads the new version,
verifies its signature, installs it and restarts the app. If the running agent is older than the one
inside the app, a banner offers **Update the agent**.

## Agent only

### Requirements

| | Windows 10/11 (x64) | Linux (x86_64) |
|---|---|---|
| Download | `MukiraFlow-<version>-windows-x64-setup.exe` (app with agent), or `mukiraflow-agent-windows-x64.exe` | `MukiraFlow-<version>-linux-x86_64.AppImage` (app with agent), or `mukiraflow-agent-linux-x86_64` |
| Extra packages | **None** from v0.1.0-preview.2 on. **v0.1.0-preview.1 only:** Microsoft Visual C++ Redistributable 2015–2022 (x64) | None |
| Permissions | A normal user account. No administrator rights. | Write access to `/dev/uinput` (one-time setup below) to be controlled from another computer |
| Network | Both computers on the same network; UDP port 47800, plus mDNS (UDP 5353) for finding each other by name | Same |

Nothing else is needed: no Rust, Node, Python, drivers or runtime downloads.

### Windows

1. Download `mukiraflow-agent-windows-x64.exe` and `SHA256SUMS` from the release into a folder of your
   choice, e.g. `Downloads`.
2. Optional: check the file. The hash printed must match the line for this file in `SHA256SUMS`:
   ```powershell
   Get-FileHash .\mukiraflow-agent-windows-x64.exe -Algorithm SHA256
   ```
3. **Only for v0.1.0-preview.1:** install the Visual C++ runtime. If you skip it, the agent fails to
   start with `VCRUNTIME140.dll was not found`.
   ```powershell
   winget install --id Microsoft.VCRedist.2015+.x64 -e
   ```
4. Check that it runs:
   ```powershell
   .\mukiraflow-agent-windows-x64.exe --version
   ```
   The build is not signed yet. If SmartScreen warns you, choose **More info → Run anyway**. If Windows
   Firewall asks, allow **Private networks** only.
5. Pair it with the other computer (see [Pairing](#pairing)), then install it for your user. This copies it
   to `%LOCALAPPDATA%\Programs\MukiraFlow`, starts it now, and starts it at every login:
   ```powershell
   .\mukiraflow-agent-windows-x64.exe install
   ```
   To remove it: `mukiraflow-agent uninstall`. Your pairings are kept.

### Linux

1. Download `mukiraflow-agent-linux-x86_64`. A downloaded file is never executable, so mark it and
   install it for your user:
   ```sh
   chmod +x mukiraflow-agent-linux-x86_64
   ./mukiraflow-agent-linux-x86_64 install
   ```
   This copies it to `~/.local/bin/mukiraflow-agent`, starts it, and starts it at login.
2. One-time setup, so other computers can move this computer's pointer. This needs `sudo` once:
   ```sh
   echo uinput | sudo tee /etc/modules-load.d/mukiraflow-uinput.conf
   sudo modprobe uinput
   echo 'KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"' \
     | sudo tee /etc/udev/rules.d/70-mukiraflow-uinput.rules
   sudo udevadm control --reload && sudo udevadm trigger --sysname-match=uinput
   ```
   Then log out and back in. Run `mukiraflow-agent probe`; it reports any remaining problem.
3. If a firewall is on (e.g. ufw), allow the agent on your home network:
   ```sh
   sudo ufw allow from 192.168.1.0/24 to any port 47800 proto udp
   sudo ufw allow from 192.168.1.0/24 to any port 5353 proto udp
   ```

## Pairing

Pair each pair of computers once.

**On computer A,** wait for a request:
```
mukiraflow-agent pair --listen
```
or, in the desktop app: **Devices → Let a computer pair with this one**.

**On computer B,** ask by A's name or IP address:
```
mukiraflow-agent pair <A's name or IP>
```
or, in the app: **Devices → Pair** next to A.

Both screens then show a six-digit code. Accept only if the codes are the same. Then say which side of
this screen the other one is on.

When pairing is done, move the pointer off that edge of the screen. **Ctrl+Alt+F12** always takes control back.

## Instructions for Claude Code

If you are asked to install MukiraFlow on a user's computer, follow these steps exactly. Stop and report
when a step fails.

1. Find the platform: on Windows `$env:PROCESSOR_ARCHITECTURE` (must be `AMD64`); on Linux `uname -m`
   (must be `x86_64`). Any other platform is not supported yet: say so and stop.
2. Find the latest release: `gh release list -R Mukira56/MukiraFlow-releases --limit 1` (public, no
   login needed), or the private `Mukira56/MukiraFlow` for v0.1.0-preview.1.
3. Download into a new, empty folder, e.g. with
   `gh release download <tag> -R Mukira56/MukiraFlow-releases -p '<asset>' -p SHA256SUMS -D <folder>`.
   Prefer the app (`MukiraFlow-*-setup.exe` / `MukiraFlow-*.AppImage`) when the user works at a
   desktop; it includes the agent and updates itself. Use the bare agent on servers or when asked.
4. Verify the hash (`Get-FileHash` on Windows, `sha256sum -c --ignore-missing SHA256SUMS` on Linux).
   If it does not match, stop and do not run the file.
5. Windows, tag `v0.1.0-preview.1` only: if `--version` fails with `VCRUNTIME140.dll`, ask the user before
   running `winget install --id Microsoft.VCRedist.2015+.x64 -e`.
6. Run `--version`. It must print `mukiraflow-agent <version> (protocol 1.0)`.
7. Check whether an agent is already running: `mukiraflow-agent status`. If one is, do not install a
   second copy; replace the binary only if the user asks.
8. Run `install` (on Linux after `chmod +x`).
9. Linux: run `mukiraflow-agent probe`. If it reports that `/dev/uinput` is not writable, show the user
   the commands in Linux step 2 and ask before running them: they need `sudo`. Never type or store the
   user's password yourself.
10. Pairing needs the user to compare codes on both screens, so do not accept a code on their behalf.
    Start `mukiraflow-agent pair --listen` (or `pair <name>`) and let the user answer the prompt.
11. Report what was installed, where, and the output of `mukiraflow-agent status`.
