import { useCallback, useRef, useState } from "react";
import { asAgentError, sendFile } from "./api";

export type TransferState = "waiting" | "sending" | "sent" | "failed" | "cancelled";

export interface Transfer {
  id: number;
  file: string;
  to: string;
  state: TransferState;
  bytes?: number;
  secs?: number;
  reason?: string;
}

interface SendResult {
  bytes: number;
  secs: number;
}

const KEEP = 40;

export function baseName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

export function useTransfers() {
  const [items, setItems] = useState<Transfer[]>([]);
  const chain = useRef<Promise<void>>(Promise.resolve());
  const nextId = useRef(1);
  const dropped = useRef(new Set<number>());

  const update = useCallback((id: number, patch: Partial<Transfer>) => {
    setItems((xs) => xs.map((x) => (x.id === id ? { ...x, ...patch } : x)));
  }, []);

  const send = useCallback(
    (device: { fingerprint: string; name: string }, paths: string[]) => {
      const fresh: Transfer[] = paths.map((p) => ({
        id: nextId.current++,
        file: baseName(p),
        to: device.name,
        state: "waiting",
      }));
      setItems((xs) => [...[...fresh].reverse(), ...xs].slice(0, KEEP));
      fresh.forEach((t, i) => {
        const path = paths[i] ?? "";
        chain.current = chain.current.then(async () => {
          if (dropped.current.has(t.id)) return;
          update(t.id, { state: "sending" });
          try {
            const r = await sendFile<SendResult>(device.fingerprint, path);
            update(t.id, { state: "sent", bytes: r.bytes, secs: r.secs });
          } catch (e) {
            const msg = asAgentError(e).message;
            const prefix = `${t.file} not sent: `;
            const reason = msg.startsWith(prefix) ? msg.slice(prefix.length) : msg;
            update(t.id, reason === "cancelled" ? { state: "cancelled" } : { state: "failed", reason });
          }
        });
      });
    },
    [update],
  );

  const clearFinished = useCallback(() => {
    setItems((xs) => xs.filter((x) => x.state === "waiting" || x.state === "sending"));
  }, []);

  const dropWaiting = useCallback(
    (id: number) => {
      dropped.current.add(id);
      update(id, { state: "cancelled" });
    },
    [update],
  );

  return { items, send, clearFinished, dropWaiting };
}

export function percent(done: number, size: number): number {
  if (size <= 0) return 100;
  return Math.min(100, Math.floor((done * 100) / size));
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let u = 0;
  while (v >= 1024 && u < units.length - 1) {
    v /= 1024;
    u++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[u]}`;
}
