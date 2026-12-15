import type { EnvironmentReport } from "../types";

interface Props {
  report: EnvironmentReport | null;
  onOpenDiagnostics: () => void;
}

export function Overview({ report, onOpenDiagnostics }: Props) {
  const blockers = report?.findings.filter((f) => f.severity === "blocker").length ?? 0;
  const warnings = report?.findings.filter((f) => f.severity === "warning").length ?? 0;

  return (
    <section>
      <header className="page-head">
        <h1>Overview</h1>
      </header>

      <div className="owner" aria-live="polite">
        <div className="owner-label">Keyboard &amp; mouse</div>
        <div className="owner-value">{report?.hostname ?? "This computer"}</div>
        <div className="owner-note">
          Input stays on this computer. Sharing starts once the background agent is
          connected — device pairing and the agent link arrive in the next release.
        </div>
      </div>

      <div className="rows">
        <div className="row">
          <span className="row-key">Background agent</span>
          <span className="row-val">
            <span className="dot idle" aria-hidden /> Not connected
          </span>
        </div>
        <div className="row">
          <span className="row-key">Paired devices</span>
          <span className="row-val muted">None</span>
        </div>
        <div className="row">
          <span className="row-key">Readiness</span>
          <span className="row-val">
            {report === null ? (
              <span className="muted">Checking…</span>
            ) : blockers > 0 ? (
              <button className="link" onClick={onOpenDiagnostics}>
                <span className="dot bad" aria-hidden /> {blockers} blocking issue
                {blockers === 1 ? "" : "s"}
              </button>
            ) : (
              <button className="link" onClick={onOpenDiagnostics}>
                <span className="dot good" aria-hidden /> Ready
                {warnings > 0 ? ` · ${warnings} warning${warnings === 1 ? "" : "s"}` : ""}
              </button>
            )}
          </span>
        </div>
      </div>
    </section>
  );
}
