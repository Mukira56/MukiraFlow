import { useState } from "react";
import type { AgentStatus, Device, Rect, Side } from "../types";

interface Props {
  status: AgentStatus;
  devices: Device[];
  onPlace: (fingerprint: string, side: Side | null) => Promise<void>;
  onSend: (fingerprint: string) => void;
  dropTarget: string | null;
}

const SIDES: Side[] = ["left", "right", "above", "below"];
const SIDE_PHRASE: Record<Side, string> = {
  left: "left of this computer",
  right: "right of this computer",
  above: "above this computer",
  below: "below this computer",
};

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** Where a neighbour's screen sits in this computer's coordinates. */
function neighbour(me: Rect, side: Side, screen: Rect | null): Box {
  // Unknown screen: assume this screen's size.
  const w = screen?.w ?? me.w;
  const h = screen?.h ?? me.h;
  switch (side) {
    case "right":
      return { x: me.w, y: (me.h - h) / 2, w, h };
    case "left":
      return { x: -w, y: (me.h - h) / 2, w, h };
    case "above":
      return { x: (me.w - w) / 2, y: -h, w, h };
    case "below":
      return { x: (me.w - w) / 2, y: me.h, w, h };
  }
}

/** The shared edge between this screen and a neighbour, as a line. */
function sharedEdge(me: Rect, side: Side, n: Box): [number, number, number, number] {
  switch (side) {
    case "right":
      return [me.w, Math.max(0, n.y), me.w, Math.min(me.h, n.y + n.h)];
    case "left":
      return [0, Math.max(0, n.y), 0, Math.min(me.h, n.y + n.h)];
    case "above":
      return [Math.max(0, n.x), 0, Math.min(me.w, n.x + n.w), 0];
    case "below":
      return [Math.max(0, n.x), me.h, Math.min(me.w, n.x + n.w), me.h];
  }
}

function modeSentence(status: AgentStatus, connected: number): { text: string; away: boolean } {
  const e = status.engine;
  if (!e) return { text: "The input engine is not responding", away: false };
  const who = e.with ?? "another computer";
  switch (e.mode) {
    case "controlling":
      return { text: `Controlling ${who}`, away: true };
    case "switching":
      return { text: `Handing control to ${who}…`, away: true };
    case "controlled":
      return { text: `Controlled by ${who}`, away: true };
    case "recovering":
      return { text: `Releasing input from ${who}`, away: true };
    default:
      return {
        text:
          connected === 0
            ? "Local — no other computer connected"
            : `Local — ${connected} computer${connected === 1 ? "" : "s"} connected`,
        away: false,
      };
  }
}

export function Desk({ status, devices, onPlace, onSend, dropTarget }: Props) {
  const [busy, setBusy] = useState<string | null>(null);
  const e = status.engine;
  const me: Rect = e?.desktop ?? { x: 0, y: 0, w: 1920, h: 1080 };
  const online = new Map((e?.peers ?? []).map((p) => [p.fingerprint, p]));
  const paired = devices.filter((d) => d.trust === "paired");
  const placed = paired.filter((d) => d.side !== null);
  const unplaced = paired.filter((d) => d.side === null);
  const freeSides = SIDES.filter((s) => !placed.some((d) => d.side === s));
  const mode = modeSentence(status, online.size);

  // Fit everything into the drawing: this screen plus each side that is
  // used or offered.
  const shown = placed.map((d) => ({
    d,
    box: neighbour(me, d.side as Side, online.get(d.fingerprint)?.screen ?? null),
  }));
  const slots = unplaced.length > 0 ? freeSides.map((s) => ({ s, box: neighbour(me, s, null) })) : [];
  const all: Box[] = [{ x: 0, y: 0, w: me.w, h: me.h }, ...shown.map((x) => x.box), ...slots.map((x) => x.box)];
  const minX = Math.min(...all.map((b) => b.x));
  const minY = Math.min(...all.map((b) => b.y));
  const maxX = Math.max(...all.map((b) => b.x + b.w));
  const maxY = Math.max(...all.map((b) => b.y + b.h));
  const pad = Math.max(me.w, me.h) * 0.06;
  const view = `${minX - pad} ${minY - pad} ${maxX - minX + 2 * pad} ${maxY - minY + 2 * pad}`;
  // Stroke widths in screen units, so lines stay hairline-thin at any scale.
  const unit = (maxX - minX + 2 * pad) / 640;

  const place = async (fp: string, side: Side | null) => {
    setBusy(fp);
    try {
      await onPlace(fp, side);
    } finally {
      setBusy(null);
    }
  };

  return (
    <section>
      <header className="page-head">
        <h1>Desk</h1>
      </header>

      <p className={mode.away ? "status-line away" : "status-line"} aria-live="polite">
        {mode.text}
      </p>

      <figure className="plan" aria-label="Arrangement of screens">
        <svg viewBox={view} role="img" aria-hidden="true" preserveAspectRatio="xMidYMid meet">
          {slots.map(({ s, box }) => {
            const only = unplaced.length === 1 ? unplaced[0] : null;
            return (
              <g
                key={s}
                className={only ? "slot pick" : "slot"}
                onClick={only ? () => void place(only.fingerprint, s) : undefined}
              >
                <rect
                  x={box.x + unit * 8}
                  y={box.y + unit * 8}
                  width={box.w - unit * 16}
                  height={box.h - unit * 16}
                  strokeWidth={unit}
                  strokeDasharray={`${unit * 5} ${unit * 4}`}
                />
                <text
                  x={box.x + box.w / 2}
                  y={box.y + box.h / 2}
                  fontSize={unit * 15}
                  textAnchor="middle"
                  dominantBaseline="middle"
                >
                  {only ? `put ${only.name} ${s}` : s}
                </text>
              </g>
            );
          })}
          {shown.map(({ d, box }) => {
            const p = online.get(d.fingerprint);
            const meta = p
              ? [p.screen ? `${p.screen.w}×${p.screen.h}` : null, p.rtt_ms !== null ? `${p.rtt_ms.toFixed(1)} ms` : null]
                  .filter(Boolean)
                  .join(" · ") || "connected"
              : "offline";
            return (
              <g
                key={d.fingerprint}
                className={["screen peer", p ? "live" : "", dropTarget === d.fingerprint ? "drop-target" : ""].join(" ")}
                data-drop={p ? d.fingerprint : undefined}
              >
                <rect x={box.x} y={box.y} width={box.w} height={box.h} strokeWidth={unit} />
                <text x={box.x + unit * 12} y={box.y + unit * 24} fontSize={unit * 15} className="screen-name">
                  {d.name}
                </text>
                <text x={box.x + unit * 12} y={box.y + unit * 42} fontSize={unit * 11} className="screen-meta">
                  {meta}
                </text>
              </g>
            );
          })}
          <g className="screen me">
            <rect x={0} y={0} width={me.w} height={me.h} strokeWidth={unit * 1.5} />
            <text x={unit * 12} y={unit * 24} fontSize={unit * 15} className="screen-name">
              {status.device}
            </text>
            <text x={unit * 12} y={unit * 42} fontSize={unit * 11} className="screen-meta">
              this computer · {me.w}×{me.h}
            </text>
          </g>
          {/* Crossing edges last, so they sit on top of both outlines. */}
          {shown.map(({ d, box }) => {
            const active =
              e?.with === d.name &&
              (e.mode === "controlling" || e.mode === "controlled" || e.mode === "switching");
            const [x1, y1, x2, y2] = sharedEdge(me, d.side as Side, box);
            return (
              <line
                key={`edge-${d.fingerprint}`}
                x1={x1}
                y1={y1}
                x2={x2}
                y2={y2}
                className={active ? "edge active" : "edge"}
                strokeWidth={unit * (active ? 6 : 2.5)}
              />
            );
          })}
        </svg>
        <figcaption className="sr-only">
          {placed.length === 0
            ? "No other screen is placed yet."
            : placed.map((d) => `${d.name}: ${SIDE_PHRASE[d.side as Side]}`).join(". ")}
        </figcaption>
      </figure>

      <h2>Placement</h2>
      {paired.length === 0 ? (
        <div className="empty">
          <p>No computer is paired yet. On the other computer run</p>
          <code className="cmd">mukiraflow-agent pair --listen</code>
          <p>
            then here run <code className="inline">mukiraflow-agent pair &lt;its name&gt;</code> and
            compare the codes.
          </p>
        </div>
      ) : (
        <ul className="placements">
          {paired.map((d) => (
            <li
              key={d.fingerprint}
              className={dropTarget === d.fingerprint ? "placement drop-target" : "placement"}
              data-drop={online.has(d.fingerprint) ? d.fingerprint : undefined}
            >
              <div className="placement-who">
                <span className="name">{d.name}</span>
                <span className="state">
                  <span className={online.has(d.fingerprint) ? "dot live" : "dot"} aria-hidden="true" />
                  {online.has(d.fingerprint) ? "connected" : "offline"}
                </span>
                {online.has(d.fingerprint) ? (
                  <button className="text-btn send-btn" onClick={() => onSend(d.fingerprint)}>
                    Send files…
                  </button>
                ) : null}
              </div>
              <div className="segmented" role="radiogroup" aria-label={`Where is ${d.name}?`}>
                {[...SIDES, null].map((s) => {
                  const taken = s !== null && s !== d.side && placed.some((p) => p.side === s);
                  return (
                    <button
                      key={s ?? "none"}
                      role="radio"
                      aria-checked={d.side === s}
                      disabled={busy === d.fingerprint || taken}
                      title={taken ? "Another computer is already there" : undefined}
                      onClick={() => void place(d.fingerprint, s)}
                    >
                      {s ?? "not placed"}
                    </button>
                  );
                })}
              </div>
            </li>
          ))}
        </ul>
      )}
      {unplaced.length > 0 && paired.length > 0 ? (
        <p className="hint">
          A computer that is not placed can still connect, but the pointer cannot reach it. Pick the
          side its screen is on.
        </p>
      ) : null}
    </section>
  );
}
