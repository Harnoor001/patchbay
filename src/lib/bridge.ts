// Test-only transport. See crates/patchbay-bridge.

import type { Transport } from "./ipc";
import type { SessionEvent } from "./types";

export async function connect(): Promise<Transport> {
  const p = new URLSearchParams(location.search);
  const ws = new WebSocket(`ws://127.0.0.1:${p.get("port")}`);
  ws.binaryType = "arraybuffer";
  await new Promise((ok, no) => {
    ws.onopen = ok;
    ws.onerror = no;
  });
  ws.send(p.get("token")!);

  let next = 1;
  const waiting = new Map<number, { ok: (v: never) => void; no: (e: unknown) => void }>();
  const events = new Map<string, (e: SessionEvent) => void>();
  const data = new Map<string, (b: Uint8Array) => void>();
  const listeners = new Map<string, ((p: never) => void)[]>();

  ws.onmessage = (m) => {
    if (m.data instanceof ArrayBuffer) {
      const b = new Uint8Array(m.data);
      const id = new TextDecoder().decode(b.subarray(1, 1 + b[0]));
      data.get(id)?.(b.subarray(1 + b[0]));
      return;
    }
    const v = JSON.parse(m.data);
    if (v.changed) listeners.get("changed")?.forEach((f) => f(undefined as never));
    else if (v.emit) listeners.get(v.emit)?.forEach((f) => f(v.payload as never));
    else if (v.session) events.get(v.session)?.(v.event);
    else {
      const w = waiting.get(v.id);
      waiting.delete(v.id);
      if (v.error) w?.no(v.error);
      else w?.ok(v.ok as never);
    }
  };

  const call = <T>(name: string, args: unknown) =>
    new Promise<T>((ok, no) => {
      const id = next++;
      waiting.set(id, { ok: ok as never, no });
      ws.send(JSON.stringify({ id, name, args }));
    });

  const emit = (event: string, payload: unknown) => listeners.get(event)?.forEach((f) => f(payload as never));
  Object.assign(window, { engine: call, emit });
  return {
    call,
    openSession(req, onEvent, onData) {
      events.set(req.sessionId, onEvent);
      data.set(req.sessionId, onData);
      return call("open_session", req);
    },
    testConnection(req, onEvent) {
      events.set(req.sessionId, onEvent);
      return call("test_connection", req);
    },
    write: (id, d) => call("write_session", { id, data: d }),
    on: (event, f) => void listeners.set(event, [...(listeners.get(event) ?? []), f]),
    quit: async () => {},
  };
}
