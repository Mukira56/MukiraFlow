import { useCallback, useEffect, useState } from "react";
import { getAppInfo, getEnvironmentReport } from "./api";
import { Diagnostics } from "./screens/Diagnostics";
import { Overview } from "./screens/Overview";
import type { AppInfo, EnvironmentReport } from "./types";

type Screen = "overview" | "diagnostics";

const NAV: { id: Screen; label: string }[] = [
  { id: "overview", label: "Overview" },
  { id: "diagnostics", label: "Diagnostics" },
];

export function App() {
  const [screen, setScreen] = useState<Screen>("overview");
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [report, setReport] = useState<EnvironmentReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [probing, setProbing] = useState(false);

  const probe = useCallback(() => {
    setProbing(true);
    setError(null);
    getEnvironmentReport()
      .then(setReport)
      .catch((e: unknown) => setError(String(e)))
      .finally(() => setProbing(false));
  }, []);

  useEffect(() => {
    getAppInfo()
      .then(setInfo)
      .catch((e: unknown) => setError(String(e)));
    probe();
  }, [probe]);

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
          {info ? (
            <>
              v{info.version}
              <br />
              protocol {info.protocol}
            </>
          ) : null}
        </footer>
      </nav>
      <main className="content">
        {error ? (
          <div className="banner error" role="alert">
            {error}
          </div>
        ) : null}
        {screen === "overview" ? (
          <Overview report={report} onOpenDiagnostics={() => setScreen("diagnostics")} />
        ) : (
          <Diagnostics report={report} probing={probing} onReprobe={probe} />
        )}
      </main>
    </div>
  );
}
