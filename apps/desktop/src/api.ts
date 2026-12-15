import { invoke } from "@tauri-apps/api/core";
import type { AgentError, AgentStatus, AppInfo, Device, EnvironmentReport, Side } from "./types";

const inTauri = "__TAURI_INTERNALS__" in window;

/** Tauri command; in a plain browser during development, a mock agent. */
async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!inTauri && import.meta.env.DEV) {
    const { mockInvoke } = await import("./mock");
    return mockInvoke<T>(cmd, args);
  }
  return invoke<T>(cmd, args);
}

export const getAppInfo = () => call<AppInfo>("app_info");
export const getEnvironmentReport = () => call<EnvironmentReport>("environment_report");

export const getAgentStatus = () => call<AgentStatus>("agent_status");
export const getDevices = () => call<Device[]>("agent_devices");
export const setLayout = (fingerprint: string, side: Side | null) =>
  call("set_layout", { fingerprint, side });
export const revokeDevice = (fingerprint: string) => call("revoke_device", { fingerprint });
export const takeBackControl = () => call("take_back_control");

/** Normalise whatever a command rejected with. */
export function asAgentError(e: unknown): AgentError {
  if (e && typeof e === "object" && "kind" in e && "message" in e) {
    return e as AgentError;
  }
  return { kind: "failed", message: String(e) };
}
