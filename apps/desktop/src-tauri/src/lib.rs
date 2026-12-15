//! MukiraFlow desktop shell.
//!
//! The desktop app is a *client* of the agent and is never on the input
//! path. In Milestone 1 it exposes read-only commands that run in-process;
//! from Milestone 2 it talks to the agent over local IPC.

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

pub fn run() {
    let result = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![app_info, environment_report])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("MukiraFlow desktop failed to start: {e}");
        std::process::exit(1);
    }
}
