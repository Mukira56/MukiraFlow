// Mirrors platform/src/report.rs. Keep in sync.

export type Severity = "blocker" | "warning" | "info";

export interface Finding {
  severity: Severity;
  code: string;
  message: string;
}

export type DeviceAccess = "ok" | "permission_denied" | "missing" | "error";

export interface InputDevice {
  name: string;
  node: string | null;
  kind: "keyboard" | "pointer" | "other";
  access: DeviceAccess;
}

export interface LinuxReport {
  distro: string | null;
  kernel: string | null;
  display_server: "wayland" | "x11" | "tty" | "unknown";
  session_type: string | null;
  desktop: string | null;
  wayland_display: string | null;
  x11_display: string | null;
  is_root: boolean;
  in_input_group: boolean;
  uinput: DeviceAccess;
  input_devices: InputDevice[];
  clipboard_tools: string[];
}

export interface Monitor {
  device: string;
  primary: boolean;
  x: number;
  y: number;
  width: number;
  height: number;
  dpi: number | null;
}

export interface WindowsReport {
  product: string | null;
  display_version: string | null;
  build: number | null;
  ubr: number | null;
  integrity: "untrusted" | "low" | "medium" | "high" | "system" | "unknown";
  remote_session: boolean;
  per_monitor_dpi_aware: boolean;
  monitors: Monitor[];
}

export interface EnvironmentReport {
  os: string;
  arch: string;
  hostname: string | null;
  linux: LinuxReport | null;
  windows: WindowsReport | null;
  findings: Finding[];
}

export interface AppInfo {
  version: string;
  protocol: string;
  bundled_agent: boolean;
}

// Mirrors services/agent/src/ipc.rs and engine::EngineStatus. Keep in sync.

export type Side = "left" | "right" | "above" | "below";

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export type Mode = "idle" | "local" | "switching" | "controlling" | "controlled" | "recovering";

export interface PeerStatus {
  fingerprint: string;
  name: string;
  side: Side | null;
  screen: Rect | null;
  rtt_ms: number | null;
}

export interface EngineStatus {
  capture: string;
  injection: boolean;
  desktop: Rect;
  mode: Mode;
  with: string | null;
  peers: PeerStatus[];
}

export interface PairingPending {
  name: string;
  fingerprint: string;
  short: string;
  code: string;
  initiator: boolean;
  decided: boolean;
}

export interface PairingOutcome {
  seq: number;
  result: "paired" | "rejected" | "cancelled" | "failed";
  name: string | null;
  fingerprint: string | null;
  message: string;
}

export interface PairingState {
  listening: boolean;
  listen_secs_left: number | null;
  busy: string | null;
  pending: PairingPending | null;
  last: PairingOutcome | null;
  seq: number;
}

export interface AgentStatus {
  version: string;
  device: string;
  fingerprint: string;
  discovery: boolean;
  engine: EngineStatus | null;
  pairing?: PairingState;
  transfers?: LiveTransfer[];
}

export interface LiveTransfer {
  id: number;
  direction: "out" | "in";
  name: string;
  peer: string;
  size: number;
  done: number;
  state: "active" | "done" | "failed";
  detail: string | null;
  secs: number;
}

export type Trust = "paired" | "revoked" | "unknown";

export interface Device {
  fingerprint: string;
  short: string;
  name: string;
  trust: Trust;
  side: Side | null;
  addr: string | null;
  online: boolean;
  lan_addr: string | null;
}

export interface AgentError {
  kind: "not_running" | "refused" | "failed";
  message: string;
}
