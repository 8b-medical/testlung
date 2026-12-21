// Client for the testlung HTTP and WebSocket API (crates/testlung-server).

export type Connection =
  | { kind: 'serial'; port: string }
  | { kind: 'rfc2217'; address: string }
  | { kind: 'ssh'; destination: string; remote_port: number };

export type LinkState = 'disconnected' | 'connecting' | 'zeroing' | 'streaming' | 'waiting' | 'error';
export type Sensor = 'v1' | 'v2';

export interface Status {
  state: LinkState;
  error: string | null;
  connection: Connection | null;
  connection_fixed: boolean;
  frames: number;
  bad_frames: number;
  frame_rate_hz: number;
  zero: { proximal: number; lung: number; high: number; user: number } | null;
  check_code: string | null;
  pvl: string | null;
  compliance: number;
  lung_sensor: Sensor;
  zero_frames: number;
}

export interface Units {
  proximal_cmh2o: number;
  lung_cmh2o: number;
  high_psi: number;
  user_volts: number;
}

export interface Sample {
  seq: number;
  t: number;
  raw: [number, number, number, number, number];
  reading: Units | null;
  unfiltered: Units | null;
  volume_ml: number | null;
}

export type Event =
  | ({ type: 'status' } & Status)
  | { type: 'history'; t: number | null; samples: Sample[] }
  | ({ type: 'sample' } & Sample);

export interface Port {
  name: string;
  description: string | null;
}

export interface SettingsPatch {
  check_code?: string | null;
  compliance?: number;
  lung_sensor?: Sensor;
}

/**
 * Where the API is: asked of the desktop app, or the server this page came from. With
 * `bun run dev`, the usual local server.
 */
export async function apiBase(): Promise<string> {
  if ('__TAURI_INTERNALS__' in window) {
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke<string>('api_base');
  }
  return import.meta.env.DEV ? 'http://127.0.0.1:7217' : location.origin;
}

export class Api {
  constructor(readonly base: string) {}

  private async call<T>(method: string, path: string, body?: string, contentType = 'application/json'): Promise<T> {
    const res = await fetch(this.base + path, {
      method,
      body,
      headers: body === undefined ? undefined : { 'content-type': contentType },
    });
    const text = await res.text();
    if (!res.ok) {
      let message = text;
      try {
        message = JSON.parse(text).error ?? text;
      } catch {
        // Not JSON: keep the text.
      }
      throw new Error(message || `${res.status} ${res.statusText}`);
    }
    return JSON.parse(text) as T;
  }

  status = () => this.call<Status>('GET', '/api/status');
  ports = () => this.call<Port[]>('GET', '/api/ports');
  connect = (c: Connection) => this.call<Status>('POST', '/api/connect', JSON.stringify(c));
  disconnect = () => this.call<Status>('POST', '/api/disconnect');
  zero = () => this.call<Status>('POST', '/api/zero');
  update = (patch: SettingsPatch) => this.call<Status>('PATCH', '/api/settings', JSON.stringify(patch));
  setPvl = (name: string, text: string) =>
    this.call<Status>('PUT', `/api/pvl?name=${encodeURIComponent(name)}`, text, 'text/plain');
  clearPvl = () => this.call<Status>('DELETE', '/api/pvl');

  /** Subscribe to events, reconnecting after a drop. Returns a function that closes it. */
  stream(onEvent: (e: Event) => void, onOpen: (open: boolean) => void): () => void {
    let ws: WebSocket | null = null;
    let closed = false;
    let retry: number | undefined;
    const open = () => {
      ws = new WebSocket(this.base.replace(/^http/, 'ws') + '/api/stream');
      ws.onopen = () => onOpen(true);
      ws.onmessage = m => onEvent(JSON.parse(m.data as string) as Event);
      ws.onclose = () => {
        onOpen(false);
        if (!closed) retry = window.setTimeout(open, 1000);
      };
    };
    open();
    return () => {
      closed = true;
      window.clearTimeout(retry);
      ws?.close();
    };
  }
}
