# Building and running on Linux (Parrot OS / Debian)

## Build prerequisites

```sh
sudo apt-get install -y build-essential curl pkg-config \
  libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev \
  libayatana-appindicator3-dev libxdo-dev libssl-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # Rust stable
# Node.js 22+ (Parrot's repository version may be too old; use NodeSource or nvm)
```

## Build

```sh
cd apps/desktop && npm ci && npm run build && cd ../..
cargo build --workspace --release
```

Or skip building: download the static **`mukiraflow-agent-x86_64-unknown-linux-musl`**
artifact from the latest CI run on GitHub (Actions → CI → Artifacts). It
runs on any x86_64 Linux.

## Readiness check (run this on the Parrot machine)

```sh
chmod +x mukiraflow-agent
./mukiraflow-agent probe          # human-readable
./mukiraflow-agent probe --json   # for bug reports
```

Run it **from a terminal inside your graphical session**, not over SSH.
Otherwise the display-server detection has no session environment to read.
The command exits with status 2 if a blocker was found.

## Input device permissions

MukiraFlow runs as your user, never as root. It needs:

* **write access to `/dev/uinput`**, to inject input from other computers;
* **read access to `/dev/input/event*`**, to share *this* computer's
  keyboard and mouse.

Neither is granted by default, and MukiraFlow will not change system
permissions for you. To grant them yourself:

```sh
# 1. Load uinput at boot
echo uinput | sudo tee /etc/modules-load.d/uinput.conf
sudo modprobe uinput

# 2. Let the 'input' group use uinput (event devices are already group 'input' on Debian)
echo 'KERNEL=="uinput", SUBSYSTEM=="misc", GROUP="input", MODE="0660", OPTIONS+="static_node=uinput"' \
  | sudo tee /etc/udev/rules.d/70-mukiraflow-uinput.rules
sudo udevadm control --reload-rules && sudo udevadm trigger

# 3. Add yourself to 'input', then log out and back in
sudo usermod -aG input "$USER"
```

**Security trade-off.** Any program running as a member of `input` can read
every keystroke and inject input. That is the capability MukiraFlow needs,
and it is equivalent to what `input` group membership already means. Do this
only on a machine where you trust the programs you run as your own user. A
narrower design, with a small privileged helper that opens only the needed
devices and passes file descriptors to the agent, is under evaluation for
Milestone 3.

## X11 vs Wayland

The probe reports which one you are on. MukiraFlow's input path works below
the display server (evdev/uinput), so both are expected to work for
capture and injection. Edge detection on Wayland has extra constraints; see
`docs/ARCHITECTURE.md` §6. **No compositor has been validated yet.**
