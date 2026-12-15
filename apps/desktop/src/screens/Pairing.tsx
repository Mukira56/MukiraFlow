import { useState } from "react";
import type { PairingState } from "../types";

export function PairingPrompt({
  pairing,
  onDecide,
}: {
  pairing: PairingState;
  onDecide: (accept: boolean) => Promise<void>;
}) {
  const [sending, setSending] = useState(false);
  const p = pairing.pending;
  if (!p) {
    return pairing.busy ? (
      <div className="pairbar quiet" role="status">
        Reaching {pairing.busy}…
      </div>
    ) : null;
  }
  const decide = async (accept: boolean) => {
    setSending(true);
    try {
      await onDecide(accept);
    } finally {
      setSending(false);
    }
  };
  return (
    <div className="pairbar" role="alertdialog" aria-labelledby="pair-h" aria-describedby="pair-q">
      <p id="pair-h" className="pair-head">
        Pairing with <strong>{p.name}</strong> <code className="fp">{p.short}</code>
      </p>
      <div className="pair-code" aria-label={`Code ${p.code.split("").join(" ")}`}>
        {p.code}
      </div>
      {p.decided ? (
        <p className="pair-q">Waiting for {p.name} to confirm…</p>
      ) : (
        <>
          <p id="pair-q" className="pair-q">
            Does {p.name} show exactly this code? Accept only if it does: a different code means
            something is in between.
          </p>
          <div className="pair-actions">
            <button className="btn primary" disabled={sending} onClick={() => void decide(true)}>
              The codes match
            </button>
            <button className="text-btn danger" disabled={sending} onClick={() => void decide(false)}>
              They don’t match
            </button>
          </div>
        </>
      )}
    </div>
  );
}

function clock(secs: number): string {
  return `${Math.floor(secs / 60)}:${String(secs % 60).padStart(2, "0")}`;
}

export function PairSection({
  myName,
  pairing,
  onListen,
  onPairWith,
}: {
  myName: string;
  pairing: PairingState | undefined;
  onListen: (open: boolean) => Promise<void>;
  onPairWith: (target: string) => Promise<void>;
}) {
  const [target, setTarget] = useState("");
  if (!pairing) {
    return (
      <p className="hint">
        This agent is too old to pair from the app. Update it, or run{" "}
        <code className="inline">mukiraflow-agent pair --listen</code> in a terminal.
      </p>
    );
  }
  const inProgress = pairing.pending !== null || pairing.busy !== null;
  return (
    <div className="pair-section">
      {pairing.listening ? (
        <div className="pair-wait" role="status">
          <p>
            <span className="dot live pulse" aria-hidden="true" /> Waiting for a pairing request
            {pairing.listen_secs_left !== null ? ` · ${clock(pairing.listen_secs_left)} left` : ""}
          </p>
          <p className="hint">
            On the other computer, choose <strong>Pair</strong> next to {myName}, or run{" "}
            <code className="inline">mukiraflow-agent pair {myName}</code>.
          </p>
          <button className="text-btn" onClick={() => void onListen(false)}>
            Stop waiting
          </button>
        </div>
      ) : (
        <>
          <p className="hint">
            Pairing introduces two computers once: one waits, the other asks, and you compare a
            six-digit code on both screens.
          </p>
          <button className="btn" disabled={inProgress} onClick={() => void onListen(true)}>
            Let a computer pair with this one
          </button>
        </>
      )}
      <form
        className="pair-by"
        onSubmit={(e) => {
          e.preventDefault();
          if (target.trim()) void onPairWith(target.trim());
        }}
      >
        <label htmlFor="pair-target">Or ask a waiting computer by name or address</label>
        <div className="pair-by-row">
          <input
            id="pair-target"
            value={target}
            onChange={(e) => setTarget(e.target.value)}
            placeholder="win-laptop or 192.168.1.104"
            spellCheck={false}
            autoComplete="off"
          />
          <button className="btn" type="submit" disabled={inProgress || !target.trim()}>
            Pair
          </button>
        </div>
      </form>
    </div>
  );
}
