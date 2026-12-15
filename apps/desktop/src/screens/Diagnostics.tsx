import type { ReactNode } from "react";
import type { DeviceAccess, EnvironmentReport, Finding } from "../types";

interface Props {
  report: EnvironmentReport | null;
  probing: boolean;
  onReprobe: () => void;
}

const ACCESS_LABEL: Record<DeviceAccess, string> = {
  ok: "Accessible",
  permission_denied: "Permission denied",
  missing: "Missing",
  error: "Error",
};

function Fact({ k, v }: { k: string; v: ReactNode }) {
  return (
    <div className="row">
      <span className="row-key">{k}</span>
      <span className="row-val mono">{v ?? "—"}</span>
    </div>
  );
}

function FindingItem({ f }: { f: Finding }) {
  return (
    <li className={`finding ${f.severity}`}>
      <span className="sev">{f.severity}</span>
      <div>
        <p>{f.message}</p>
        <code>{f.code}</code>
      </div>
    </li>
  );
}

export function Diagnostics({ report, probing, onReprobe }: Props) {
  return (
    <section>
      <header className="page-head">
        <h1>Diagnostics</h1>
        <button className="btn" onClick={onReprobe} disabled={probing}>
          {probing ? "Checking…" : "Check again"}
        </button>
      </header>

      {report === null ? (
        <p className="muted">Inspecting this computer…</p>
      ) : (
        <>
          <h2>Findings</h2>
          {report.findings.length === 0 ? (
            <p className="muted">No issues found.</p>
          ) : (
            <ul className="findings">
              {report.findings.map((f) => (
                <FindingItem key={f.code} f={f} />
              ))}
            </ul>
          )}

          <h2>System</h2>
          <div className="rows">
            <Fact k="Host" v={report.hostname} />
            <Fact k="Platform" v={`${report.os} / ${report.arch}`} />
            {report.windows ? (
              <>
                <Fact
                  k="Windows"
                  v={`${report.windows.product ?? "?"} ${report.windows.display_version ?? ""} (build ${report.windows.build ?? "?"}.${report.windows.ubr ?? "?"})`}
                />
                <Fact k="Integrity level" v={report.windows.integrity} />
                <Fact k="Remote session" v={report.windows.remote_session ? "yes" : "no"} />
                <Fact
                  k="Per-monitor DPI aware"
                  v={report.windows.per_monitor_dpi_aware ? "yes" : "no"}
                />
              </>
            ) : null}
            {report.linux ? (
              <>
                <Fact k="Distribution" v={report.linux.distro} />
                <Fact k="Kernel" v={report.linux.kernel} />
                <Fact k="Display server" v={report.linux.display_server} />
                <Fact k="Desktop" v={report.linux.desktop} />
                <Fact k="uinput" v={ACCESS_LABEL[report.linux.uinput]} />
                <Fact k="In input group" v={report.linux.in_input_group ? "yes" : "no"} />
                <Fact
                  k="Clipboard tools"
                  v={report.linux.clipboard_tools.join(", ") || "none"}
                />
              </>
            ) : null}
          </div>

          {report.windows && report.windows.monitors.length > 0 ? (
            <>
              <h2>Monitors</h2>
              <table className="table">
                <thead>
                  <tr>
                    <th>Device</th>
                    <th>Resolution</th>
                    <th>Position</th>
                    <th>DPI</th>
                  </tr>
                </thead>
                <tbody>
                  {report.windows.monitors.map((m) => (
                    <tr key={m.device}>
                      <td>
                        {m.device}
                        {m.primary ? <span className="tag">primary</span> : null}
                      </td>
                      <td className="mono">
                        {m.width}×{m.height}
                      </td>
                      <td className="mono">
                        {m.x}, {m.y}
                      </td>
                      <td className="mono">
                        {m.dpi ?? "?"}
                        {m.dpi ? ` (${Math.round((m.dpi / 96) * 100)}%)` : ""}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </>
          ) : null}

          {report.linux && report.linux.input_devices.length > 0 ? (
            <>
              <h2>Input devices</h2>
              <table className="table">
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>Kind</th>
                    <th>Node</th>
                    <th>Access</th>
                  </tr>
                </thead>
                <tbody>
                  {report.linux.input_devices.map((d, i) => (
                    <tr key={`${d.node ?? "none"}-${i}`}>
                      <td>{d.name}</td>
                      <td>{d.kind}</td>
                      <td className="mono">{d.node ?? "—"}</td>
                      <td>{ACCESS_LABEL[d.access]}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </>
          ) : null}
        </>
      )}
    </section>
  );
}
