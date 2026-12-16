//! MukiraFlow desktop shell.
//!
//! The desktop app is a *client* of the agent and is never on the input
//! path. It talks to the running agent over the local control interface
//! (`mf_ipc`); the environment probe runs in-process.

use serde::Serialize;

#[derive(Debug, Serialize)]
struct AppInfo {
    version: &'static str,
    protocol: String,
    bundled_agent: bool,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        protocol: mf_protocol::version::CURRENT.to_string(),
        bundled_agent: bundled_agent_path().is_some(),
    }
}

fn bundled_agent_path() -> Option<std::path::PathBuf> {
    let name = if cfg!(windows) {
        "mukiraflow-agent.exe"
    } else {
        "mukiraflow-agent"
    };
    let path = std::env::current_exe().ok()?.parent()?.join(name);
    path.is_file().then_some(path)
}

fn stop_old_agent() {
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("taskkill");
        c.args(["/F", "/IM", "mukiraflow-agent.exe"]);
        c
    } else {
        let mut c = std::process::Command::new("pkill");
        c.args(["-TERM", "-f", "mukiraflow-agent run"]);
        c
    };
    let _ = cmd.output();
}

#[derive(Debug, Serialize)]
struct UpdateInfo {
    version: String,
    notes: Option<String>,
}

#[tauri::command]
async fn check_update(app: tauri::AppHandle) -> Result<Option<UpdateInfo>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;
    Ok(update.map(|u| UpdateInfo {
        version: u.version.clone(),
        notes: u.body.clone(),
    }))
}

#[tauri::command]
async fn install_update(app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("this is already the latest version")?;
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| e.to_string())?;
    app.restart()
}

#[tauri::command]
async fn start_bundled_agent() -> Result<serde_json::Value, AgentError> {
    let failed = |message: String| AgentError {
        kind: "failed",
        message,
    };
    let path = bundled_agent_path()
        .ok_or_else(|| failed("this copy of the app does not include the agent".into()))?;
    tauri::async_runtime::spawn_blocking(move || {
        if mf_ipc::request(&Request::Status).is_ok() {
            if let Err(IpcError::Agent(_)) = mf_ipc::request(&Request::Quit) {
                stop_old_agent();
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while mf_ipc::request(&Request::Status).is_ok() {
                if std::time::Instant::now() > deadline {
                    return Err(failed("the running agent did not stop".into()));
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
        let out = std::process::Command::new(&path)
            .arg("install")
            .output()
            .map_err(|e| failed(format!("could not run {}: {e}", path.display())))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            return Err(failed(if err.is_empty() {
                "the agent could not be installed".into()
            } else {
                err
            }));
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while mf_ipc::request(&Request::Status).is_err() {
            if std::time::Instant::now() > deadline {
                return Err(failed("the agent was installed but did not start".into()));
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        Ok(serde_json::Value::Null)
    })
    .await
    .map_err(|e| failed(e.to_string()))?
}

/// Probing touches the filesystem and Win32, so it runs off the UI thread.
#[tauri::command]
async fn environment_report() -> Result<mf_platform::EnvironmentReport, String> {
    tauri::async_runtime::spawn_blocking(mf_platform::probe)
        .await
        .map_err(|e| e.to_string())
}

use mf_ipc::{IpcError, Request};

/// Error shape the UI understands: `not_running` gets its own screen.
#[derive(Debug, Serialize)]
struct AgentError {
    kind: &'static str,
    message: String,
}

impl From<IpcError> for AgentError {
    fn from(e: IpcError) -> Self {
        let kind = match e {
            IpcError::NotRunning(_) => "not_running",
            IpcError::Agent(_) => "refused",
            _ => "failed",
        };
        Self {
            kind,
            message: e.to_string(),
        }
    }
}

/// One request to the agent, off the UI thread.
async fn agent(req: Request) -> Result<serde_json::Value, AgentError> {
    tauri::async_runtime::spawn_blocking(move || mf_ipc::request(&req))
        .await
        .map_err(|e| AgentError {
            kind: "failed",
            message: e.to_string(),
        })?
        .map_err(AgentError::from)
}

#[tauri::command]
async fn agent_status() -> Result<serde_json::Value, AgentError> {
    agent(Request::Status).await
}

#[tauri::command]
async fn agent_devices() -> Result<serde_json::Value, AgentError> {
    agent(Request::Devices).await
}

#[tauri::command]
async fn set_layout(
    fingerprint: String,
    side: Option<mf_protocol::Side>,
) -> Result<serde_json::Value, AgentError> {
    agent(Request::Layout { fingerprint, side }).await
}

#[tauri::command]
async fn revoke_device(fingerprint: String) -> Result<serde_json::Value, AgentError> {
    agent(Request::Revoke { fingerprint }).await
}

#[tauri::command]
async fn send_file(device: String, path: String) -> Result<serde_json::Value, AgentError> {
    agent(Request::SendFile { device, path }).await
}

#[tauri::command]
async fn pair_listen(open: bool) -> Result<serde_json::Value, AgentError> {
    agent(Request::PairListen { open }).await
}

#[tauri::command]
async fn pair_with(target: String) -> Result<serde_json::Value, AgentError> {
    agent(Request::PairWith { target }).await
}

#[tauri::command]
async fn pair_decide(accept: bool) -> Result<serde_json::Value, AgentError> {
    agent(Request::PairDecide { accept }).await
}

#[tauri::command]
async fn cancel_transfer(id: u64) -> Result<serde_json::Value, AgentError> {
    agent(Request::CancelTransfer { id }).await
}

#[tauri::command]
async fn take_back_control() -> Result<serde_json::Value, AgentError> {
    agent(Request::Emergency).await
}

pub fn run() {
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            app_info,
            environment_report,
            agent_status,
            agent_devices,
            set_layout,
            revoke_device,
            send_file,
            pair_listen,
            pair_with,
            pair_decide,
            cancel_transfer,
            check_update,
            install_update,
            start_bundled_agent,
            take_back_control
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("MukiraFlow desktop failed to start: {e}");
        std::process::exit(1);
    }
}
