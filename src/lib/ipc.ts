// The only way the UI reaches the engine. In the app this is Tauri's IPC. In end-to-end tests
// (`--mode bridge`) it is a local WebSocket, which production builds leave out entirely.

import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { AppError, ConnectionInfo, Profile, Purpose, SessionEvent } from "./types";

export interface OpenRequest {
  sessionId: string;
  /** Left out for a terminal on this computer. */
  hostId?: string;
  profileId?: string;
  keyId?: string;
  purpose?: Purpose;
  /** Use a connection to the same place that is already open. */
  share?: boolean;
  /** Which tmux session a terminal keeps. */
  slot?: number;
  cols: number;
  rows: number;
}

export interface TestRequest {
  sessionId: string;
  profile: Profile;
  hostId: string | null;
  password: string | null;
}

export interface Transport {
  call<T>(name: string, args: unknown): Promise<T>;
  openSession(req: OpenRequest, onEvent: (e: SessionEvent) => void, onData: (b: Uint8Array) => void): Promise<void>;
  testConnection(req: TestRequest, onEvent: (e: SessionEvent) => void): Promise<ConnectionInfo>;
  write(id: string, data: string): Promise<void>;
  on(event: "changed" | "menu" | "dropped" | "dragging" | "close-requested" | "notified", f: (payload: never) => void): void;
  /** Ends the app once the user has agreed to close open sessions. */
  quit(): Promise<void>;
}

type Incoming = SessionEvent | ArrayBuffer;

const tauri: Transport = {
  call: (name, args) => invoke("rpc", { name, args: args ?? {} }),
  openSession(request, onEvent, onData) {
    const channel = new Channel<Incoming>((m) => (m instanceof ArrayBuffer ? onData(new Uint8Array(m)) : onEvent(m)));
    return invoke("open_session", { request, channel });
  },
  testConnection(request, onEvent) {
    const channel = new Channel<Incoming>((m) => {
      if (!(m instanceof ArrayBuffer)) onEvent(m);
    });
    return invoke("test_connection", { request, channel });
  },
  write: (id, data) => invoke("write_session", { id, data }),
  on: (event, f) => void listen(event, (e) => f(e.payload as never)),
  quit: () => invoke("quit"),
};

let transport: Transport = tauri;

export async function startTransport() {
  if (import.meta.env.MODE === "bridge") {
    transport = await (await import("./bridge")).connect();
  }
}

export const ipc = {
  call: <T = void>(name: string, args?: unknown) => transport.call<T>(name, args ?? {}),
  openSession: (...a: Parameters<Transport["openSession"]>) => transport.openSession(...a),
  testConnection: (...a: Parameters<Transport["testConnection"]>) => transport.testConnection(...a),
  write: (id: string, data: string) => transport.write(id, data),
  on: (...a: Parameters<Transport["on"]>) => transport.on(...a),
  quit: () => transport.quit(),
};

export function asError(e: unknown): AppError {
  if (e && typeof e === "object" && "message" in e) return e as AppError;
  return { code: "internal", message: typeof e === "string" ? e : "Something went wrong." };
}
