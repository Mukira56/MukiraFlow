import { useState } from "react";
import type { Device } from "../types";

interface Props {
  myName: string;
  myFingerprint: string;
  discovery: boolean;
  devices: Device[];
  onRevoke: (fingerprint: string) => Promise<void>;
}

const TRUST_WORD = { paired: "paired", revoked: "revoked", unknown: "not paired" } as const;

function groupFingerprint(hex: string): string {
  return (hex.match(/.{1,4}/g) ?? []).join(" ");
}

export function Devices({ myName, myFingerprint, discovery, devices, onRevoke }: Props) {
  const [confirm, setConfirm] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const known = devices.filter((d) => d.trust !== "unknown");
  const nearby = devices.filter((d) => d.trust === "unknown");

  const revoke = async (fp: string) => {
    setBusy(true);
    try {
      await onRevoke(fp);
      setConfirm(null);
    } finally {
      setBusy(false);
    }
  };

  return (
    <section>
      <header className="page-head">
        <h1>Devices</h1>
      </header>

      <div className="identity">
        <span className="label">This computer</span>
        <span className="name">{myName}</span>
        <code className="fp" title="Key fingerprint: compare it with what the other computer shows">
          {groupFingerprint(myFingerprint)}
        </code>
      </div>

      <h2>Paired</h2>
      {known.length === 0 ? (
        <div className="empty">
          <p>Nothing paired yet. Pairing needs both computers, once:</p>
          <code className="cmd">mukiraflow-agent pair --listen</code>
          <p>
            on one of them, and <code className="inline">mukiraflow-agent pair &lt;its name&gt;</code> on
            the other. Compare the six-digit codes on both screens before accepting.
          </p>
        </div>
      ) : (
        <ul className="device-list">
          {known.map((d) => (
            <li key={d.fingerprint} className={d.trust === "revoked" ? "device revoked" : "device"}>
              {confirm === d.fingerprint ? (
                <div className="confirm" role="alertdialog" aria-label={`Revoke ${d.name}?`}>
                  <span>
                    Revoke <strong>{d.name}</strong>? It is disconnected now and must pair again.
                  </span>
                  <span className="actions">
                    <button className="text-btn danger" disabled={busy} onClick={() => void revoke(d.fingerprint)}>
                      Revoke
                    </button>
                    <button className="text-btn" disabled={busy} onClick={() => setConfirm(null)} autoFocus>
                      Keep
                    </button>
                  </span>
                </div>
              ) : (
                <>
                  <div className="device-main">
                    <span className="name">{d.name}</span>
                    <code className="fp">{d.short}</code>
                  </div>
                  <div className="device-state">
                    {d.trust === "revoked" ? (
                      <span className="word">revoked</span>
                    ) : (
                      <span className="word">
                        <span className={d.online ? "dot live" : "dot"} aria-hidden="true" />
                        {d.online ? "connected" : "offline"}
                      </span>
                    )}
                    <span className="addr">{d.lan_addr ?? d.addr ?? "no address yet"}</span>
                  </div>
                  <div className="device-actions">
                    {d.trust === "paired" ? (
                      <button className="text-btn" onClick={() => setConfirm(d.fingerprint)}>
                        Revoke
                      </button>
                    ) : null}
                  </div>
                </>
              )}
            </li>
          ))}
        </ul>
      )}

      <h2>On this network</h2>
      {!discovery ? (
        <p className="hint">Discovery is off ([network] discovery = false). Devices are reached by address.</p>
      ) : nearby.length === 0 ? (
        <p className="hint">No other unpaired MukiraFlow computer is announcing itself right now.</p>
      ) : (
        <ul className="device-list">
          {nearby.map((d) => (
            <li key={d.fingerprint} className="device">
              <div className="device-main">
                <span className="name">{d.name}</span>
                <code className="fp">{d.short}</code>
              </div>
              <div className="device-state">
                <span className="word">{TRUST_WORD[d.trust]}</span>
                <span className="addr">{d.lan_addr}</span>
              </div>
              <div className="device-actions">
                <code className="inline">mukiraflow-agent pair {d.name}</code>
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
