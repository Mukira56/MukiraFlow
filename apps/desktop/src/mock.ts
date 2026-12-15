// Development-only stand-in for the agent, so the UI can be designed and
// screenshot-tested in a browser (`npm run dev`, then `?scenario=...`).
// Never part of the Tauri build: api.ts only loads it when the Tauri
// bridge is absent and Vite is in dev mode.

import type { AgentStatus, Device } from "./types";

const ME = "e2925247ee73b95c" + "0d4f".repeat(12);
const WIN = "8198cf1fe4d40be4ee168d29ee1897b1979efd50c6d9c73de61c1153eed8760e";
const DESK = "31aa90c2b7d84f0f9e1c5a2b77e0c3d1f00ab12cd34ef5678901234567890abc";

type Scenario = "idle" | "controlling" | "controlled" | "unplaced" | "empty" | "down";

function scenario(): Scenario {
  const s = new URLSearchParams(window.location.search).get("scenario");
  return (s as Scenario) ?? "idle";
}

let winSide: Device["side"] = "right";

function devices(): Device[] {
  const s = scenario();
  if (s === "empty") return [];
  const list: Device[] = [
    {
      fingerprint: WIN,
      short: "8198-cf1f-e4d4-0be4",
      name: "win-laptop",
      trust: "paired",
      side: s === "unplaced" ? null : winSide,
      addr: "192.168.1.104:47800",
      online: true,
      lan_addr: "192.168.1.104:47800",
    },
    {
      fingerprint: DESK,
      short: "31aa-90c2-b7d8-4f0f",
      name: "studio-desktop",
      trust: "revoked",
      side: null,
      addr: "192.168.1.20:47800",
      online: false,
      lan_addr: null,
    },
  ];
  list.push({
    fingerprint: "77".repeat(32),
    short: "7777-7777-7777-7777",
    name: "kitchen-pc",
    trust: "unknown",
    side: null,
    addr: null,
    online: false,
    lan_addr: "192.168.1.31:47800",
  });
  return list;
}

function status(): AgentStatus {
  const s = scenario();
  const mode = s === "controlling" ? "controlling" : s === "controlled" ? "controlled" : s === "empty" ? "idle" : "local";
  return {
    version: "0.1.0",
    device: "parrot",
    fingerprint: ME,
    discovery: true,
    engine: {
      capture: "unavailable",
      injection: true,
      desktop: { x: 0, y: 0, w: 1829, h: 1029 },
      mode,
      with: mode === "controlling" || mode === "controlled" ? "win-laptop" : null,
      peers:
        s === "empty"
          ? []
          : [
              {
                fingerprint: WIN,
                name: "win-laptop",
                side: winSide,
                screen: { x: 0, y: 0, w: 1920, h: 1080 },
                rtt_ms: 1.4,
              },
            ],
    },
  };
}

export async function mockInvoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  await new Promise((r) => setTimeout(r, 60));
  if (scenario() === "down" && cmd.startsWith("agent")) {
    throw { kind: "not_running", message: "the agent is not running" };
  }
  switch (cmd) {
    case "app_info":
      return { version: "0.1.0", protocol: "1.0" } as T;
    case "agent_status":
      return status() as T;
    case "agent_devices":
      return devices() as T;
    case "set_layout":
      winSide = (args?.side as Device["side"]) ?? null;
      return null as T;
    case "revoke_device":
    case "take_back_control":
      return null as T;
    case "environment_report":
      return {
        os: "linux",
        arch: "x86_64",
        hostname: "parrot",
        linux: null,
        windows: null,
        findings: [
          {
            severity: "info",
            code: "linux.wayland",
            message: "Wayland session. Injection uses uinput (validated on KDE Plasma 6.3).",
          },
        ],
      } as T;
    default:
      throw { kind: "failed", message: `mock: unknown command ${cmd}` };
  }
}
