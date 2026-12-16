// Development-only stand-in for the agent, so the UI can be designed and
// screenshot-tested in a browser (`npm run dev`, then `?scenario=...`).
// Never part of the Tauri build: api.ts only loads it when the Tauri
// bridge is absent and Vite is in dev mode.

import type { AgentStatus, Device, LiveTransfer, PairingState } from "./types";

const ME = "e2925247ee73b95c" + "0d4f".repeat(12);
const WIN = "8198cf1fe4d40be4ee168d29ee1897b1979efd50c6d9c73de61c1153eed8760e";
const DESK = "31aa90c2b7d84f0f9e1c5a2b77e0c3d1f00ab12cd34ef5678901234567890abc";

type Scenario = "transferring" | "idle" | "controlling" | "controlled" | "unplaced" | "empty" | "down" | "pairing" | "listening" | "stale";

function scenario(): Scenario {
  const s = new URLSearchParams(window.location.search).get("scenario");
  return (s as Scenario) ?? "idle";
}

let winSide: Device["side"] = "right";
let listening = scenario() === "listening";
let decided = false;

function pairing(): PairingState {
  const pending =
    scenario() === "pairing"
      ? {
          name: "kitchen-pc",
          fingerprint: "77".repeat(32),
          short: "7777-7777-7777-7777",
          code: "556 848",
          initiator: false,
          decided,
        }
      : null;
  return {
    listening: listening && !pending,
    listen_secs_left: listening ? 272 : null,
    busy: null,
    pending,
    last: null,
    seq: 0,
  };
}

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

const sends: { id: number; name: string; size: number; start: number }[] = [];
const SEND_MS = 12_000;

function transfers(): LiveTransfer[] {
  const now = Date.now();
  const out: LiveTransfer[] = sends.map((x) => {
    const t = Math.min(1, (now - x.start) / SEND_MS);
    return {
      id: x.id,
      direction: "out",
      name: x.name,
      peer: "win-laptop",
      size: x.size,
      done: Math.floor(x.size * t),
      state: t < 1 ? "active" : "done",
      detail: null,
      secs: (now - x.start) / 1000,
    };
  });
  if (scenario() !== "transferring") return out;
  const t = ((now / 1000) % 40) / 40;
  return [
    {
      id: 900,
      direction: "in",
      name: "parrot-7.1-amd64.iso",
      peer: "win-laptop",
      size: 5_368_709_120,
      done: Math.floor(5_368_709_120 * t),
      state: "active",
      detail: null,
      secs: 12,
    },
    {
      id: 901,
      direction: "in",
      name: "invoice-march.pdf",
      peer: "win-laptop",
      size: 482_113,
      done: 482_113,
      state: "done",
      detail: "/home/mukira/Downloads/MukiraFlow/invoice-march.pdf",
      secs: 0.3,
    },
    ...out,
  ];
}

function status(): AgentStatus {
  const s = scenario();
  const mode = s === "controlling" ? "controlling" : s === "controlled" ? "controlled" : s === "empty" ? "idle" : "local";
  return {
    version: s === "stale" ? "0.1.0-preview.1" : "0.1.0-preview.2",
    device: "parrot",
    fingerprint: ME,
    discovery: true,
    pairing: pairing(),
    transfers: transfers(),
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
      return { version: "0.1.0-preview.2", protocol: "1.0", bundled_agent: true } as T;
    case "check_update":
      await new Promise((r) => setTimeout(r, 600));
      return { version: "0.1.0-preview.3", notes: null } as T;
    case "install_update":
      await new Promise((r) => setTimeout(r, 60_000));
      return null as T;
    case "start_bundled_agent":
      await new Promise((r) => setTimeout(r, 800));
      return null as T;
    case "agent_status":
      return status() as T;
    case "agent_devices":
      return devices() as T;
    case "pair_listen":
      listening = Boolean(args?.open);
      return pairing() as T;
    case "pair_decide":
      decided = true;
      return pairing() as T;
    case "pair_with":
      return pairing() as T;
    case "set_layout":
      winSide = (args?.side as Device["side"]) ?? null;
      return null as T;
    case "send_file": {
      const path = String(args?.path ?? "");
      const name = path.split("/").pop() ?? path;
      if (scenario() === "transferring" && !path.includes("disk-image")) {
        const x = { id: sends.length + 1, name, size: 2_147_483_648, start: Date.now() };
        sends.push(x);
        await new Promise((r) => setTimeout(r, SEND_MS));
        return { to: "win-laptop", name, bytes: x.size, secs: SEND_MS / 1000 } as T;
      }
      await new Promise((r) => setTimeout(r, 900));
      if (path.includes("disk-image")) {
        throw {
          kind: "refused",
          message: `${name} not sent: the other computer refused the file: larger than its limit of 4096 MiB`,
        };
      }
      return { to: "win-laptop", name, bytes: 3_250_000, secs: 0.41 } as T;
    }
    case "cancel_transfer":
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

export async function mockPickFiles(): Promise<string[]> {
  await new Promise((r) => setTimeout(r, 60));
  return [
    "/home/mukira/Documents/quarterly report.pdf",
    "/home/mukira/Pictures/IMG_2041.jpg",
    "/home/mukira/Downloads/parrot-disk-image.iso",
  ];
}
