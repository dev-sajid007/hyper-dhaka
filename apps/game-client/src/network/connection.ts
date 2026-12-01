// WebSocket transport: ticketed handshake, automatic reconnect with backoff,
// optional artificial latency.
import { decode, encode } from "@msgpack/msgpack";
import {
  MAX_CLIENT_MESSAGE_BYTES,
  PROTOCOL_VERSION,
  type ClientMessage,
  type ServerMessage,
  type Welcome,
} from "@hyper-dhaka/game-types";

import { AuthFailure, backoffMs } from "./auth";

export type ConnectionState =
  | "connecting"
  | "handshaking"
  | "connected"
  | "reconnecting"
  /** Terminal: the same account connected elsewhere. */
  | "replaced"
  /** Terminal: the account session ended; sign in again. */
  | "signed_out"
  | "closed"
  | "error";

/** Supplies a session ticket; `force` asks for a fresh one. */
export type TicketSource = (force: boolean) => Promise<string>;

export interface LatencySimulation {
  /** One-way delay added in each direction (ms). */
  lagMs: number;
  /** Uniform random extra delay 0…jitter (ms); order is preserved. */
  jitterMs: number;
}

export interface ConnectionEvents {
  onState(state: ConnectionState, detail?: string): void;
  onWelcome(welcome: Welcome): void;
  onMessage(msg: ServerMessage, receivedAtMs: number): void;
}

const SERVER_TYPES = new Set(["welcome", "snapshot", "error", "pong"]);

export function decodeServerMessage(data: ArrayBuffer): ServerMessage | null {
  try {
    const m = decode(new Uint8Array(data)) as { type?: unknown } | null;
    if (!m || typeof m !== "object" || typeof m.type !== "string" || !SERVER_TYPES.has(m.type)) return null;
    return m as ServerMessage;
  } catch {
    return null;
  }
}

export function encodeClientMessage(msg: ClientMessage): Uint8Array<ArrayBuffer> {
  const bytes = new Uint8Array(encode(msg));
  if (bytes.byteLength > MAX_CLIENT_MESSAGE_BYTES) throw new Error(`message too large: ${bytes.byteLength}`);
  return bytes;
}

/** Delays callbacks by lag + jitter while preserving order. */
class DelayLine {
  private lastAt = 0;
  constructor(private readonly sim: LatencySimulation) {}

  run(fn: () => void): void {
    if (this.sim.lagMs <= 0 && this.sim.jitterMs <= 0) {
      fn();
      return;
    }
    const now = performance.now();
    const at = Math.max(this.lastAt, now + this.sim.lagMs + Math.random() * this.sim.jitterMs);
    this.lastAt = at;
    setTimeout(fn, at - now);
  }
}

export class GameConnection {
  private ws: WebSocket | null = null;
  private outbound: DelayLine;
  private inbound: DelayLine;
  private attempt = 0;
  private lastError: string | null = null;
  private stopped = false;
  private retryTimer: ReturnType<typeof setTimeout> | null = null;
  state: ConnectionState = "connecting";

  constructor(
    private readonly url: string,
    private readonly events: ConnectionEvents,
    private readonly ticket: TicketSource,
    latency: LatencySimulation = { lagMs: 0, jitterMs: 0 },
  ) {
    this.outbound = new DelayLine(latency);
    this.inbound = new DelayLine(latency);
  }

  /** Open (or re-open) the connection. Safe to call after a terminal state. */
  connect(): void {
    this.stopped = false;
    if (this.retryTimer) clearTimeout(this.retryTimer);
    this.retryTimer = null;
    void this.open();
  }

  private async open(): Promise<void> {
    this.setState("connecting");
    // A ticket rejected last time (expired, server restarted with a new
    // key) is replaced with a fresh one.
    const force = this.lastError === "unauthorized";
    this.lastError = null;
    let ticket: string;
    try {
      ticket = await this.ticket(force);
    } catch (e) {
      if (e instanceof AuthFailure && e.status !== 0 && e.status < 500 && e.status !== 429) {
        this.setState("signed_out", e.message);
        return;
      }
      this.retry(e instanceof Error ? e.message : String(e));
      return;
    }
    if (this.stopped) return;
    const ws = new WebSocket(this.url);
    ws.binaryType = "arraybuffer";
    this.ws = ws;
    ws.onopen = () => {
      this.setState("handshaking");
      this.send({ type: "hello", version: PROTOCOL_VERSION, sessionTicket: ticket });
    };
    ws.onmessage = (ev) => {
      if (!(ev.data instanceof ArrayBuffer)) return;
      const data = ev.data;
      this.inbound.run(() => this.handle(data));
    };
    ws.onclose = (ev) => {
      if (this.ws !== ws) return;
      this.ws = null;
      // Let queued inbound frames (the error explaining the close) land first.
      this.inbound.run(() => this.closed(ev.reason || `code ${ev.code}`));
    };
  }

  private closed(reason: string): void {
    if (this.stopped || this.state === "error") return;
    if (this.lastError === "session_replaced") {
      this.setState("replaced", "signed in from another tab or device");
      return;
    }
    if (this.lastError === "unsupported_version") {
      this.setState("error", "client is out of date: reload the page");
      return;
    }
    this.retry(reason);
  }

  private retry(reason: string): void {
    const delay = backoffMs(this.attempt);
    this.attempt += 1;
    this.setState("reconnecting", `${reason}; retrying in ${(delay / 1000).toFixed(1)} s`);
    this.retryTimer = setTimeout(() => {
      this.retryTimer = null;
      if (!this.stopped) void this.open();
    }, delay);
  }

  private handle(data: ArrayBuffer): void {
    const msg = decodeServerMessage(data);
    if (!msg) {
      console.warn("dropping undecodable server frame");
      return;
    }
    if (msg.type === "welcome") {
      if (msg.version !== PROTOCOL_VERSION) {
        this.setState("error", `server protocol ${msg.version} != ${PROTOCOL_VERSION}`);
        this.close();
        return;
      }
      this.attempt = 0;
      this.setState("connected");
      this.events.onWelcome(msg);
      return;
    }
    if (msg.type === "error") {
      this.lastError = msg.code;
      console.warn(`server error ${msg.code}: ${msg.message}`);
    }
    this.events.onMessage(msg, performance.now());
  }

  send(msg: ClientMessage): void {
    const bytes = encodeClientMessage(msg);
    this.outbound.run(() => {
      if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(bytes);
    });
  }

  close(): void {
    this.stopped = true;
    if (this.retryTimer) clearTimeout(this.retryTimer);
    this.retryTimer = null;
    this.ws?.close(1000, "client closing");
    this.ws = null;
    this.setState("closed", "disconnected");
  }

  private setState(state: ConnectionState, detail?: string): void {
    this.state = state;
    this.events.onState(state, detail);
  }
}
