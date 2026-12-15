# Building on Windows 11

## Prerequisites

Each of these can be installed with `winget` (the first needs an
administrator prompt):

```powershell
winget install Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --add Microsoft.VisualStudio.Component.Windows11SDK.22621 --includeRecommended"
winget install Rustlang.Rustup          # then: rustup default stable-x86_64-pc-windows-msvc
winget install OpenJS.NodeJS.LTS
```

WebView2 ships with Windows 11.

Keep the repository **outside OneDrive-synced folders**: syncing `target/`
and `node_modules/` slows builds and can lock files.

## Build and test

```powershell
cd apps\desktop; npm ci; npm run build; cd ..\..
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Run

```powershell
cargo run -p mukiraflow-agent -- probe     # readiness report
cargo run -p mukiraflow-agent -- run       # foreground agent; Ctrl-C to stop
cd apps\desktop; npm run tauri dev         # desktop UI with hot reload
```

## Runtime notes

* The agent runs at Medium integrity, as a normal user process. Windows
  User Interface Privilege Isolation (UIPI) blocks injection into elevated
  windows, UAC prompts and the lock screen from that level. This is a known
  limitation; see `docs/ARCHITECTURE.md` §6.
* The agent opts into per-monitor-v2 DPI awareness at startup, so monitor
  geometry is in physical pixels.
