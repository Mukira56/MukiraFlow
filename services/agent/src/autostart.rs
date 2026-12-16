//! Per-user installation: copy the agent to a stable location and start it
//! at login. No administrator rights are used, and nothing outside the
//! user's own profile is touched.
//!
//! * Linux: `~/.local/bin/mukiraflow-agent` plus an XDG autostart entry
//!   (`~/.config/autostart/mukiraflow-agent.desktop`). The desktop session
//!   runs it with the Wayland/D-Bus environment the portals and clipboard
//!   need.
//! * Windows: `%LOCALAPPDATA%\Programs\MukiraFlow\mukiraflow-agent.exe`
//!   plus an `HKCU\...\Run` value. At sign-in it starts through
//!   `conhost --headless`, so no console window appears; `install` starts it
//!   right away without a window (see `start_detached`).

use std::path::{Path, PathBuf};

fn current_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("cannot locate this program: {e}"))
}

fn copy_if_different(from: &Path, to: &Path) -> Result<(), String> {
    let same = match (from.canonicalize(), to.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if same {
        return Ok(());
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    // Copy under a temporary name first so the target is never half-written.
    let tmp = to.with_extension("new");
    std::fs::copy(from, &tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, to).map_err(|e| format!("{}: {e}", to.display()))
}

#[cfg(target_os = "linux")]
fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_owned())
}

#[cfg(target_os = "linux")]
fn desktop_entry(bin: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=MukiraFlow agent\n\
         Comment=Share keyboard, mouse and clipboard with your other computers\n\
         Exec=\"{}\" run\n\
         Icon=input-mouse\n\
         Terminal=false\n\
         NoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n\
         X-KDE-autostart-phase=2\n",
        bin.display()
    )
}

/// The agent's control socket answers: one is already running.
#[cfg(target_os = "linux")]
fn agent_running() -> bool {
    mf_ipc::request(&mf_ipc::Request::Status).is_ok()
}

#[cfg(target_os = "linux")]
pub fn install() -> Result<String, String> {
    use std::os::unix::fs::PermissionsExt;
    let home = home()?;
    let bin = home.join(".local/bin/mukiraflow-agent");
    if agent_running() {
        return Err(
            "an agent is already running; stop it first (Ctrl-C in its terminal), then install"
                .into(),
        );
    }
    copy_if_different(&current_exe()?, &bin)?;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| e.to_string())?;
    let dir = home.join(".config/autostart");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let entry = dir.join("mukiraflow-agent.desktop");
    std::fs::write(&entry, desktop_entry(&bin)).map_err(|e| e.to_string())?;
    // Start it now, detached from this terminal.
    std::process::Command::new(&bin)
        .arg("run")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("installed, but could not start the agent: {e}"))?;
    Ok(format!(
        "installed {}\nstarts at login via {}\nthe agent is starting in the background (logs: mukiraflow-agent paths)",
        bin.display(),
        entry.display()
    ))
}

#[cfg(target_os = "linux")]
pub fn uninstall() -> Result<String, String> {
    let home = home()?;
    let entry = home.join(".config/autostart/mukiraflow-agent.desktop");
    let removed = std::fs::remove_file(&entry).is_ok();
    let mut out = if removed {
        format!("removed {}", entry.display())
    } else {
        "MukiraFlow was not set to start at login".to_owned()
    };
    if agent_running() {
        out.push_str(
            "\nan agent is still running until you log out (or: pkill -f 'mukiraflow-agent run')",
        );
    }
    out.push_str(&format!(
        "\nkept {} and your pairings",
        home.join(".local/bin/mukiraflow-agent").display()
    ));
    Ok(out)
}

#[cfg(windows)]
fn install_dir() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(base).join("Programs").join("MukiraFlow"))
}

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

/// Stop other running agents (never this process).
#[cfg(windows)]
fn stop_other_agents() {
    let me = std::process::id();
    let _ = std::process::Command::new("taskkill")
        .args([
            "/F",
            "/IM",
            "mukiraflow-agent.exe",
            "/FI",
            &format!("PID ne {me}"),
        ])
        .output();
}

/// Start the installed agent now, in the background, with no window.
///
/// This does not go through `conhost --headless` like the sign-in entry
/// does: a headless conhost exits as soon as its standard input ends, and
/// when `install` is run by the desktop app (or any program that captures
/// its output) that input is already closed, so the agent died before it
/// logged anything. Started directly with `CREATE_NO_WINDOW` and no standard
/// handles, it keeps running however `install` itself was started.
///
/// Windows hands every inheritable handle to a new process, including the
/// pipes our own output goes to. The agent would hold those open for as long
/// as it runs, and a caller waiting for our output to end (the desktop app)
/// would wait forever. So ours are made non-inheritable first; `install`
/// exits right after this, so nothing else needs them.
#[cfg(windows)]
fn start_detached(exe: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    use windows_sys::Win32::Foundation::{
        HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
    };
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle takes no pointers and only reads this
        // process's handle table.
        let handle = unsafe { GetStdHandle(id) };
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            // SAFETY: `handle` is one of this process's own standard handles,
            // checked above to be valid. Only its inherit flag is cleared; a
            // failure leaves it as it was and is harmless.
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
        }
    }
    std::process::Command::new(exe)
        .arg("run")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
}

#[cfg(windows)]
pub fn install() -> Result<String, String> {
    let dir = install_dir()?;
    let exe = dir.join("mukiraflow-agent.exe");
    stop_other_agents();
    std::thread::sleep(std::time::Duration::from_millis(500));
    copy_if_different(&current_exe()?, &exe)?;
    let command = format!("conhost.exe --headless \"{}\" run", exe.display());
    let out = std::process::Command::new("reg")
        .args([
            "add",
            RUN_KEY,
            "/v",
            "MukiraFlow",
            "/t",
            "REG_SZ",
            "/d",
            &command,
            "/f",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("could not register MukiraFlow to start at sign-in".into());
    }
    start_detached(&exe).map_err(|e| format!("installed, but could not start the agent: {e}"))?;
    Ok(format!(
        "installed {}\nMukiraFlow starts when you sign in, and is starting now in the background\n\
         first run: when Windows Firewall asks, allow Private networks only",
        exe.display()
    ))
}

#[cfg(windows)]
pub fn uninstall() -> Result<String, String> {
    let _ = std::process::Command::new("reg")
        .args(["delete", RUN_KEY, "/v", "MukiraFlow", "/f"])
        .output();
    stop_other_agents();
    Ok(format!(
        "removed from sign-in and stopped the background agent\nkept {} and your pairings",
        install_dir()?.display()
    ))
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn install() -> Result<String, String> {
    Err("install is not supported on this platform".into())
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn uninstall() -> Result<String, String> {
    Err("uninstall is not supported on this platform".into())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_quotes_the_path() {
        let e = desktop_entry(Path::new("/home/a b/.local/bin/mukiraflow-agent"));
        assert!(e.contains("Exec=\"/home/a b/.local/bin/mukiraflow-agent\" run\n"));
        assert!(e.starts_with("[Desktop Entry]\n"));
    }
}
