import { formatBytes, type Transfer } from "../transfers";

interface Props {
  items: Transfer[];
  onClear: () => void;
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
  }
}

export function Transfers({ items, onClear }: Props) {
  const finished = items.some((t) => t.state === "sent" || t.state === "failed");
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
      {items.length === 0 ? (
        <p className="hint">
          Drag files from your file manager onto a connected computer in the plan, or use the Send
          files button. They arrive in that computer’s Downloads/MukiraFlow folder.
        </p>
      ) : (
        <ul className="transfer-list" aria-live="polite">
          {items.map((t) => (
            <li key={t.id} className={`transfer ${t.state}`}>
              <span className="transfer-file" title={t.file}>
                {t.file}
              </span>
              <span className="transfer-to">→ {t.to}</span>
              <span className="transfer-state">{stateText(t)}</span>
              {t.reason ? <span className="transfer-reason">{t.reason}</span> : null}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
