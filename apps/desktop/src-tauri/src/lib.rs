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
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        protocol: mf_protocol::version::CURRENT.to_string(),
    }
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
async fn take_back_control() -> Result<serde_json::Value, AgentError> {
    agent(Request::Emergency).await
}

pub fn run() {
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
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
            take_back_control
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("MukiraFlow desktop failed to start: {e}");
        std::process::exit(1);
    }
}
