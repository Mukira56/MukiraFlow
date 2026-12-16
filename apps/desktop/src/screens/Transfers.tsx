import type { LiveTransfer } from "../types";
import { formatBytes, percent, type Transfer } from "../transfers";

interface Props {
  items: Transfer[];
  live: LiveTransfer[];
  onClear: () => void;
  onCancelLive: (id: number) => void;
  onCancelWaiting: (id: number) => void;
}

function stateText(t: Transfer): string {
  switch (t.state) {
    case "waiting":
      return "waiting";
    case "sending":
      return "sending…";
    case "sent":
      return t.bytes !== undefined && t.secs !== undefined
        ? `sent · ${formatBytes(t.bytes)} in ${t.secs < 1 ? t.secs.toFixed(1) : Math.round(t.secs)} s`
        : "sent";
    case "failed":
      return "not sent";
    case "cancelled":
      return "cancelled";
  }
}

function Progress({ x }: { x: LiveTransfer }) {
  const p = percent(x.done, x.size);
  return (
    <div
      className="xfer-bar"
      role="progressbar"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={p}
      aria-label={`${x.name}: ${p} percent`}
    >
      <span style={{ width: `${p}%` }} />
    </div>
  );
}

function progressText(x: LiveTransfer): string {
  return `${percent(x.done, x.size)} % · ${formatBytes(x.done)} of ${formatBytes(x.size)}`;
}

function incomingText(x: LiveTransfer): string {
  switch (x.state) {
    case "active":
      return progressText(x);
    case "done":
      return `received · ${formatBytes(x.size)}`;
    case "failed":
      return x.detail === "cancelled" ? "cancelled" : "not received";
  }
}

export function Transfers({ items, live, onClear, onCancelLive, onCancelWaiting }: Props) {
  const incoming = live.filter((x) => x.direction === "in");
  const outgoing = (t: Transfer) =>
    t.state === "sending"
      ? live.find((x) => x.direction === "out" && x.state === "active" && x.name === t.file && x.peer === t.to)
      : undefined;
  const finished = items.some((t) => t.state === "sent" || t.state === "failed" || t.state === "cancelled");
  const empty = items.length === 0 && incoming.length === 0;
  return (
    <section className="transfers" aria-labelledby="transfers-h">
      <div className="section-head">
        <h2 id="transfers-h">Files</h2>
        {finished ? (
          <button className="text-btn" onClick={onClear}>
            Clear finished
          </button>
        ) : null}
      </div>
      {empty ? (
        <p className="hint">
          Drag files from your file manager onto a connected computer in the plan, or use the Send
          files button. They arrive in that computer’s Downloads/MukiraFlow folder.
        </p>
      ) : (
        <ul className="transfer-list" aria-live="polite">
          {incoming.map((x) => (
            <li
              key={`in-${x.id}`}
              className={`transfer in ${x.state}${x.detail === "cancelled" ? " cancelled" : ""}`}
            >
              <span className="transfer-file" title={x.detail ?? x.name}>
                {x.name}
              </span>
              <span className="transfer-to">← {x.peer}</span>
              <span className="transfer-state">{incomingText(x)}</span>
              <span className="transfer-act">
                {x.state === "active" ? (
                  <button className="text-btn" onClick={() => onCancelLive(x.id)}>
                    Cancel
                  </button>
                ) : null}
              </span>
              {x.state === "active" ? <Progress x={x} /> : null}
              {x.state === "failed" && x.detail && x.detail !== "cancelled" ? (
                <span className="transfer-reason">{x.detail}</span>
              ) : null}
            </li>
          ))}
          {items.map((t) => {
            const x = outgoing(t);
            return (
              <li key={t.id} className={`transfer ${t.state}`}>
                <span className="transfer-file" title={t.file}>
                  {t.file}
                </span>
                <span className="transfer-to">→ {t.to}</span>
                <span className="transfer-state">{x ? progressText(x) : stateText(t)}</span>
                <span className="transfer-act">
                  {x ? (
                    <button className="text-btn" onClick={() => onCancelLive(x.id)}>
                      Cancel
                    </button>
                  ) : t.state === "waiting" ? (
                    <button className="text-btn" onClick={() => onCancelWaiting(t.id)}>
                      Cancel
                    </button>
                  ) : null}
                </span>
                {x ? <Progress x={x} /> : null}
                {t.reason ? <span className="transfer-reason">{t.reason}</span> : null}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

export function TransferMeter({ live }: { live: LiveTransfer[] }) {
  const active = live.filter((x) => x.state === "active");
  if (active.length === 0) return null;
  const size = active.reduce((a, x) => a + x.size, 0);
  const done = active.reduce((a, x) => a + x.done, 0);
  const p = percent(done, size);
  const one = active.length === 1 ? active[0] : undefined;
  const verb = one ? (one.direction === "in" ? "Receiving" : "Sending") : `${active.length} files`;
  const what = one ? one.name : `${formatBytes(done)} of ${formatBytes(size)}`;
  return (
    <div className="xfer-meter" role="status">
      <div className="xfer-meter-line">
        <span>{verb}</span>
        <span className="xfer-meter-pct">{p} %</span>
      </div>
      <div className="xfer-meter-name" title={what}>
        {what}
      </div>
      <div className="xfer-bar" aria-hidden="true">
        <span style={{ width: `${p}%` }} />
      </div>
    </div>
  );
}
