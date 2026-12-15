import { invoke } from "@tauri-apps/api/core";
import type { AppInfo, EnvironmentReport } from "./types";

export const getAppInfo = () => invoke<AppInfo>("app_info");
export const getEnvironmentReport = () => invoke<EnvironmentReport>("environment_report");
