import { invoke } from "@tauri-apps/api/core";
import type { AgentError, AgentStatus, AppInfo, Device, EnvironmentReport, Side } from "./types";

const inTauri = "__TAURI_INTERNALS__" in window;
const mocked = !inTauri && import.meta.env.DEV;

/** Tauri command; in a plain browser during development, a mock agent. */
async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (mocked) {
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
export const sendFile = <T>(device: string, path: string) => call<T>("send_file", { device, path });
export const cancelTransfer = (id: number) => call<null>("cancel_transfer", { id });

export interface UpdateInfo {
  version: string;
  notes: string | null;
}

export const checkUpdate = () => call<UpdateInfo | null>("check_update");
export const installUpdate = () => call<null>("install_update");
export const startBundledAgent = () => call<null>("start_bundled_agent");

export const pairListen = (open: boolean) => call("pair_listen", { open });
export const pairWith = (target: string) => call("pair_with", { target });
export const pairDecide = (accept: boolean) => call("pair_decide", { accept });

export async function pickFiles(): Promise<string[]> {
  if (mocked) {
    const { mockPickFiles } = await import("./mock");
    return mockPickFiles();
  }
  const { open } = await import("@tauri-apps/plugin-dialog");
  const picked = await open({ multiple: true, directory: false, title: "Choose files to send" });
  if (picked === null) return [];
  return Array.isArray(picked) ? picked : [picked];
}

export type FileDrag =
  | { type: "enter" | "over"; x: number; y: number }
  | { type: "drop"; x: number; y: number; paths: string[] }
  | { type: "leave" };

export async function onFileDrag(handler: (d: FileDrag) => void): Promise<() => void> {
  if (!inTauri) return () => {};
  const { getCurrentWebview } = await import("@tauri-apps/api/webview");
  return getCurrentWebview().onDragDropEvent(({ payload }) => {
    if (payload.type === "leave") {
      handler({ type: "leave" });
      return;
    }
    const r = window.devicePixelRatio || 1;
    const x = payload.position.x / r;
    const y = payload.position.y / r;
    if (payload.type === "drop") handler({ type: "drop", x, y, paths: payload.paths });
    else handler({ type: payload.type, x, y });
  });
}

/** Normalise whatever a command rejected with. */
export function asAgentError(e: unknown): AgentError {
  if (e && typeof e === "object" && "kind" in e && "message" in e) {
    return e as AgentError;
  }
  return { kind: "failed", message: String(e) };
}
