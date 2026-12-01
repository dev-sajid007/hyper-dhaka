// WebSocket transport for protocol v1 with optional artificial latency.
import { decode, encode } from "@msgpack/msgpack";
import {
  MAX_CLIENT_MESSAGE_BYTES,
  PROTOCOL_VERSION,
  type ClientMessage,
  type ServerMessage,
  type Welcome,
} from "@hyper-dhaka/game-types";

export type ConnectionState = "connecting" | "handshaking" | "connected" | "closed" | "error";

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
  state: ConnectionState = "connecting";

  constructor(
    private readonly url: string,
    private readonly events: ConnectionEvents,
    latency: LatencySimulation = { lagMs: 0, jitterMs: 0 },
  ) {
    this.outbound = new DelayLine(latency);
    this.inbound = new DelayLine(latency);
  }

  connect(): void {
    this.setState("connecting");
    const ws = new WebSocket(this.url);
    ws.binaryType = "arraybuffer";
    this.ws = ws;
    ws.onopen = () => {
      this.setState("handshaking");
      this.send({ type: "hello", version: PROTOCOL_VERSION });
    };
    ws.onmessage = (ev) => {
      if (!(ev.data instanceof ArrayBuffer)) return;
      const data = ev.data;
      this.inbound.run(() => this.handle(data));
    };
    ws.onerror = () => this.setState("error", "websocket error");
    ws.onclose = (ev) => {
      if (this.state !== "error") this.setState("closed", ev.reason || `code ${ev.code}`);
    };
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
      this.setState("connected");
      this.events.onWelcome(msg);
      return;
    }
    if (msg.type === "error") console.warn(`server error ${msg.code}: ${msg.message}`);
    this.events.onMessage(msg, performance.now());
  }

  send(msg: ClientMessage): void {
    const bytes = encodeClientMessage(msg);
    this.outbound.run(() => {
      if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(bytes);
    });
  }

  close(): void {
    this.ws?.close(1000, "client closing");
  }

  private setState(state: ConnectionState, detail?: string): void {
    this.state = state;
    this.events.onState(state, detail);
  }
}
