import { useCallback, useEffect, useRef, useState } from "react";
import {
  asAgentError,
  cancelTransfer,
  getAgentStatus,
  getAppInfo,
  getDevices,
  getEnvironmentReport,
  onFileDrag,
  pairDecide,
  pairListen,
  pairWith,
  pickFiles,
  startBundledAgent,
  revokeDevice,
  setLayout,
  takeBackControl,
} from "./api";
import { Desk } from "./screens/Desk";
import { Devices } from "./screens/Devices";
import { Diagnostics } from "./screens/Diagnostics";
import { PairingPrompt } from "./screens/Pairing";
import { TransferMeter, Transfers } from "./screens/Transfers";
import { UpdateControl } from "./screens/Update";
import { useTransfers } from "./transfers";
import type { AgentError, AgentStatus, AppInfo, Device, EnvironmentReport, Side } from "./types";

type Screen = "desk" | "devices" | "diagnostics";

const NAV: { id: Screen; label: string }[] = [
  { id: "desk", label: "Desk" },
  { id: "devices", label: "Devices" },
  { id: "diagnostics", label: "Diagnostics" },
];

const POLL_MS = 1500;
const POLL_BUSY_MS = 400;

/** `?screen=devices` opens a section directly (handy for testing). */
function initialScreen(): Screen {
  const s = new URLSearchParams(window.location.search).get("screen");
  return NAV.some((n) => n.id === s) ? (s as Screen) : "desk";
}

export function App() {
  const [screen, setScreen] = useState<Screen>(initialScreen);
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [report, setReport] = useState<EnvironmentReport | null>(null);
  const [probing, setProbing] = useState(false);
  const [status, setStatus] = useState<AgentStatus | null>(null);
  const [devices, setDevices] = useState<Device[]>([]);
  const [agentError, setAgentError] = useState<AgentError | null>(null);
  const [notice, setNotice] = useState<{ text: string; bad: boolean } | null>(null);
  const noticeTimer = useRef<number | undefined>(undefined);
  const transfers = useTransfers();
  const [drag, setDrag] = useState<{ target: string | null } | null>(null);

  const say = useCallback((text: string, bad = false) => {
    window.clearTimeout(noticeTimer.current);
    setNotice({ text, bad });
    if (!bad) noticeTimer.current = window.setTimeout(() => setNotice(null), 2000);
  }, []);

  const probe = useCallback(() => {
    setProbing(true);
    getEnvironmentReport()
      .then(setReport)
      .catch((e: unknown) => say(String(e), true))
      .finally(() => setProbing(false));
  }, [say]);

  const moving = status?.transfers ?? [];
  const busy = moving.some((x) => x.state === "active");
  const shown = useRef("");
  const refresh = useCallback(async () => {
    try {
      const [s, d] = await Promise.all([getAgentStatus(), getDevices()]);
      const next = JSON.stringify([s, d]);
      if (next !== shown.current) {
        shown.current = next;
        setStatus(s);
        setDevices(d);
      }
      setAgentError(null);
    } catch (e) {
      shown.current = "";
      setAgentError(asAgentError(e));
    }
  }, []);

  useEffect(() => {
    getAppInfo()
      .then(setInfo)
      .catch((e: unknown) => say(String(e), true));
    probe();
  }, [probe, say]);

  useEffect(() => {
    const tick = () => {
      if (!document.hidden) void refresh();
    };
    tick();
    const t = window.setInterval(tick, busy ? POLL_BUSY_MS : POLL_MS);
    document.addEventListener("visibilitychange", tick);
    return () => {
      window.clearInterval(t);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [refresh, busy]);

  const place = async (fp: string, side: Side | null) => {
    try {
      await setLayout(fp, side);
      say(side ? `Placed ${side}. Takes effect within 2 seconds.` : "Unplaced.");
      await refresh();
    } catch (e) {
      say(asAgentError(e).message, true);
    }
  };

  const revoke = async (fp: string) => {
    try {
      await revokeDevice(fp);
      say("Revoked. It has been disconnected.");
      await refresh();
    } catch (e) {
      say(asAgentError(e).message, true);
    }
  };

  const pairing = status?.pairing;
  const seenSeq = useRef<number | null>(null);
  useEffect(() => {
    if (!pairing) return;
    if (seenSeq.current === null) {
      seenSeq.current = pairing.seq;
      return;
    }
    if (pairing.seq <= seenSeq.current) return;
    seenSeq.current = pairing.seq;
    const last = pairing.last;
    if (!last) return;
    if (last.result === "paired") {
      say(`Paired with ${last.name ?? "the other computer"}. Now put its screen where it really is.`);
      setScreen("desk");
    } else {
      say(last.message, true);
    }
  }, [pairing, say]);

  const agentCall = async (f: () => Promise<unknown>) => {
    try {
      await f();
      await refresh();
    } catch (e) {
      say(asAgentError(e).message, true);
    }
  };

  const takeBack = async () => {
    try {
      await takeBackControl();
      say("Control is back on this computer.");
      await refresh();
    } catch (e) {
      say(asAgentError(e).message, true);
    }
  };

  const live = new Set((status?.engine?.peers ?? []).map((p) => p.fingerprint));
  const reachable = devices.filter((d) => d.trust === "paired" && live.has(d.fingerprint));
  const reachableRef = useRef(reachable);
  reachableRef.current = reachable;

  const sendTo = useCallback(
    (fp: string, paths: string[]) => {
      const d = reachableRef.current.find((x) => x.fingerprint === fp);
      if (!d) {
        say("That computer is no longer connected.", true);
        return;
      }
      if (paths.length > 0) transfers.send(d, paths);
    },
    [say, transfers],
  );

  const chooseAndSend = async (fp: string) => {
    try {
      sendTo(fp, await pickFiles());
    } catch (e) {
      say(String(e), true);
    }
  };

  useEffect(() => {
    const targetAt = (x: number, y: number): string | null => {
      const hit = document.elementFromPoint(x, y)?.closest("[data-drop]");
      if (hit) return hit.getAttribute("data-drop");
      const r = reachableRef.current;
      return r.length === 1 && r[0] ? r[0].fingerprint : null;
    };
    let unlisten: (() => void) | undefined;
    let gone = false;
    void onFileDrag((d) => {
      if (d.type === "leave") {
        setDrag(null);
      } else if (d.type === "drop") {
        setDrag(null);
        const fp = targetAt(d.x, d.y);
        if (fp) {
          setScreen("desk");
          sendTo(fp, d.paths);
        } else {
          say(
            reachableRef.current.length === 0
              ? "No computer is connected, so there is nowhere to send these files."
              : "Drop the files on one of the connected computers in the plan.",
            true,
          );
        }
      } else {
        setDrag({ target: targetAt(d.x, d.y) });
      }
    }).then((u) => {
      if (gone) u();
      else unlisten = u;
    });
    return () => {
      gone = true;
      unlisten?.();
    };
  }, [say, sendTo]);

  const demoSent = useRef(false);
  useEffect(() => {
    if (!import.meta.env.DEV || demoSent.current || reachable.length === 0) return;
    if (new URLSearchParams(window.location.search).get("send") !== "demo") return;
    const first = reachable[0];
    if (!first) return;
    demoSent.current = true;
    void pickFiles().then((p) => sendTo(first.fingerprint, p));
  }, [reachable, sendTo]);

  const dragName = drag?.target ? reachable.find((d) => d.fingerprint === drag.target)?.name : null;

  const mode = status?.engine?.mode;
  const away = mode === "controlling" || mode === "switching" || mode === "controlled" || mode === "recovering";
  const agentWord = agentError ? (agentError.kind === "not_running" ? "not running" : "unreachable") : status ? "running" : "connecting";

  return (
    <div className="shell">
      <nav className="rail" aria-label="Sections">
        <div className="wordmark">
          Mukira<span>Flow</span>
        </div>
        <ul>
          {NAV.map((n) => (
            <li key={n.id}>
              <button
                className={screen === n.id ? "nav active" : "nav"}
                aria-current={screen === n.id ? "page" : undefined}
                onClick={() => setScreen(n.id)}
              >
                {n.label}
              </button>
            </li>
          ))}
        </ul>
        <footer className="rail-foot">
          <div className="agent-state">
            <span className={agentError ? "dot fault" : status ? "dot live" : "dot"} aria-hidden="true" />
            agent {agentWord}
          </div>
          {info ? (
            <div className="versions">
              <div>v{info.version}</div>
              <div>protocol {info.protocol}</div>
            </div>
          ) : null}
          <TransferMeter live={moving} />
          <UpdateControl />
        </footer>
      </nav>

      <main className={drag ? "content dragging" : "content"}>
        {drag ? (
          <div className={dragName ? "drop-banner ready" : "drop-banner"} role="status">
            {dragName
              ? `Drop to send to ${dragName}`
              : reachable.length === 0
                ? "No computer is connected"
                : "Hold the files over a connected computer in the plan"}
          </div>
        ) : null}
        {away ? (
          <div className="takeback">
            <button className="takeback-btn" onClick={() => void takeBack()}>
              Take back control
            </button>
            <span className="kbd-hint">
              or press <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>F12</kbd>
            </span>
          </div>
        ) : null}

        {info?.bundled_agent && status && !agentError && status.version !== info.version ? (
          <div className="agent-stale" role="status">
            <span>
              The agent is version {status.version}; this app includes {info.version}.
            </span>
            <button
              className="btn"
              onClick={() =>
                void agentCall(async () => {
                  await startBundledAgent();
                  say(`The agent now runs version ${info.version}.`);
                })
              }
            >
              Update the agent
            </button>
          </div>
        ) : null}

        {pairing && !agentError ? (
          <PairingPrompt pairing={pairing} onDecide={(a) => agentCall(() => pairDecide(a))} />
        ) : null}

        {notice ? (
          <div className={notice.bad ? "notice bad" : "notice"} role={notice.bad ? "alert" : "status"}>
            {notice.text}
            {notice.bad ? (
              <button className="text-btn" onClick={() => setNotice(null)}>
                Dismiss
              </button>
            ) : null}
          </div>
        ) : null}

        {screen === "diagnostics" ? (
          <Diagnostics report={report} probing={probing} onReprobe={probe} />
        ) : agentError ? (
          <AgentDown
            error={agentError}
            onRetry={() => void refresh()}
            onStart={
              info?.bundled_agent
                ? () =>
                    agentCall(async () => {
                      await startBundledAgent();
                      say("The agent is running and starts by itself when you log in.");
                    })
                : null
            }
          />
        ) : !status ? (
          <Loading />
        ) : screen === "desk" ? (
          <>
            <Desk
              status={status}
              devices={devices}
              onPlace={place}
              onSend={(fp) => void chooseAndSend(fp)}
              dropTarget={drag?.target ?? null}
              onGoPair={() => setScreen("devices")}
            />
            {transfers.items.length > 0 || reachable.length > 0 || moving.length > 0 ? (
              <Transfers
                items={transfers.items}
                live={moving}
                onClear={transfers.clearFinished}
                onCancelLive={(id) => agentCall(() => cancelTransfer(id))}
                onCancelWaiting={transfers.dropWaiting}
              />
            ) : null}
          </>
        ) : (
          <Devices
            myName={status.device}
            myFingerprint={status.fingerprint}
            discovery={status.discovery}
            devices={devices}
            onRevoke={revoke}
            pairing={pairing}
            onListen={(open) => agentCall(() => pairListen(open))}
            onPairWith={(t) => agentCall(() => pairWith(t))}
          />
        )}
      </main>
    </div>
  );
}

function Loading() {
  return (
    <section aria-busy="true" aria-label="Loading">
      <div className="skeleton w40" />
      <div className="skeleton tall" />
      <div className="skeleton w60" />
    </section>
  );
}

function AgentDown({
  error,
  onRetry,
  onStart,
}: {
  error: AgentError;
  onRetry: () => void;
  onStart: (() => Promise<void>) | null;
}) {
  const [copied, setCopied] = useState(false);
  const [starting, setStarting] = useState(false);
  const start = async () => {
    if (!onStart) return;
    setStarting(true);
    try {
      await onStart();
    } finally {
      setStarting(false);
    }
  };
  const copy = () => {
    void navigator.clipboard.writeText("mukiraflow-agent run").then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    });
  };
  return (
    <section className="agent-down">
      <h1>{error.kind === "not_running" ? "The agent is not running" : "Cannot reach the agent"}</h1>
      <p>
        The agent is the background program that shares the keyboard and mouse. This window only
        shows and changes its settings.
      </p>
      {error.kind === "not_running" && onStart ? (
        <>
          <p>Start it now. It will also start by itself whenever you log in.</p>
          <div className="cmd-row">
            <button className="btn primary" disabled={starting} onClick={() => void start()}>
              {starting ? "Starting the agent…" : "Start the agent"}
            </button>
          </div>
        </>
      ) : error.kind === "not_running" ? (
        <>
          <p>Start it in a terminal:</p>
          <div className="cmd-row">
            <code className="cmd">mukiraflow-agent run</code>
            <button className="text-btn" onClick={copy}>
              {copied ? "Copied" : "Copy"}
            </button>
          </div>
        </>
      ) : (
        <p className="error-text">{error.message}</p>
      )}
      <button className={onStart && error.kind === "not_running" ? "text-btn" : "btn"} onClick={onRetry}>
        Try again
      </button>
    </section>
  );
}
