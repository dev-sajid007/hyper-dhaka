// Tiny external store bridging the game loop to React. The game publishes at
// a low rate (a few Hz); React never runs inside the per-frame loop.
import type { ConnectionState } from "../network/connection";

export interface HudState {
  connection: ConnectionState | "loading";
  detail: string | null;
  playerId: number | null;
  fps: number;
  serverTick: number | null;
  rttMs: number | null;
  renderer: string;
  players: number;
  pointerLocked: boolean;
  lagMs: number;
  correctionM: number;
  anim: string;
  chunks: string;
  attribution: string | null;
  mapName: string | null;
}

export class HudStore {
  private state: HudState = {
    connection: "loading",
    detail: null,
    playerId: null,
    fps: 0,
    serverTick: null,
    rttMs: null,
    renderer: "…",
    players: 0,
    pointerLocked: false,
    lagMs: 0,
    correctionM: 0,
    anim: "—",
    chunks: "—",
    attribution: null,
    mapName: null,
  };
  private listeners = new Set<() => void>();

  get = (): HudState => this.state;

  subscribe = (fn: () => void): (() => void) => {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  };

  set(patch: Partial<HudState>): void {
    this.state = { ...this.state, ...patch };
    for (const fn of this.listeners) fn();
  }
}
