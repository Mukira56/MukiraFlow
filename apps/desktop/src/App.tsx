import { useCallback, useEffect, useRef, useState } from "react";
import {
  asAgentError,
  getAgentStatus,
  getAppInfo,
  getDevices,
  getEnvironmentReport,
  revokeDevice,
  setLayout,
  takeBackControl,
} from "./api";
import { Desk } from "./screens/Desk";
import { Devices } from "./screens/Devices";
import { Diagnostics } from "./screens/Diagnostics";
import type { AgentError, AgentStatus, AppInfo, Device, EnvironmentReport, Side } from "./types";

type Screen = "desk" | "devices" | "diagnostics";

const NAV: { id: Screen; label: string }[] = [
  { id: "desk", label: "Desk" },
  { id: "devices", label: "Devices" },
  { id: "diagnostics", label: "Diagnostics" },
];

const POLL_MS = 1500;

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

  const refresh = useCallback(async () => {
    try {
      const [s, d] = await Promise.all([getAgentStatus(), getDevices()]);
      setStatus(s);
      setDevices(d);
      setAgentError(null);
    } catch (e) {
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
    void refresh();
    const t = window.setInterval(() => void refresh(), POLL_MS);
    return () => window.clearInterval(t);
  }, [refresh]);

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

  const takeBack = async () => {
    try {
      await takeBackControl();
      say("Control is back on this computer.");
      await refresh();
    } catch (e) {
      say(asAgentError(e).message, true);
    }
  };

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
              v{info.version} · protocol {info.protocol}
            </div>
          ) : null}
        </footer>
      </nav>

      <main className="content">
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
          <AgentDown error={agentError} onRetry={() => void refresh()} />
        ) : !status ? (
          <Loading />
        ) : screen === "desk" ? (
          <Desk status={status} devices={devices} onPlace={place} />
        ) : (
          <Devices
            myName={status.device}
            myFingerprint={status.fingerprint}
            discovery={status.discovery}
            devices={devices}
            onRevoke={revoke}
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

function AgentDown({ error, onRetry }: { error: AgentError; onRetry: () => void }) {
  const [copied, setCopied] = useState(false);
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
      {error.kind === "not_running" ? (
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
      <button className="btn" onClick={onRetry}>
        Try again
      </button>
    </section>
  );
}
