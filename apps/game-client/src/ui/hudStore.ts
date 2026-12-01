// Tiny external store bridging the game loop to React. The game publishes at
// a low rate (a few Hz); React never runs inside the per-frame loop.
import type { PresetName } from "../engine/graphics";
import type { ConnectionState } from "../network/connection";

export interface HudState {
  connection: ConnectionState | "loading";
  detail: string | null;
  playerId: number | null;
  playerName: string | null;
  guest: boolean;
  fps: number;
  serverTick: number | null;
  rttMs: number | null;
  renderer: string;
  players: number;
  /** Pedestrians within interest range. */
  npcs: number;
  /** Game time of day, HH:MM. */
  clock: string | null;
  pointerLocked: boolean;
  lagMs: number;
  correctionM: number;
  anim: string;
  chunks: string;
  attribution: string | null;
  mapName: string | null;
  preset: PresetName | null;
  /** Fraction of native resolution being rendered. */
  renderScale: number;
  /** Context action shown at the bottom of the screen (e.g. "E — Drive car"). */
  prompt: string | null;
  speedKmh: number | null;
}

export class HudStore {
  private state: HudState = {
    connection: "loading",
    detail: null,
    playerId: null,
    playerName: null,
    guest: false,
    fps: 0,
    serverTick: null,
    rttMs: null,
    renderer: "…",
    players: 0,
    npcs: 0,
    clock: null,
    pointerLocked: false,
    lagMs: 0,
    correctionM: 0,
    anim: "—",
    chunks: "—",
    attribution: null,
    mapName: null,
    preset: null,
    renderScale: 1,
    prompt: null,
    speedKmh: null,
  };
  private presetListener: ((p: PresetName) => void) | null = null;
  private actions: { reconnect?: () => void; logout?: () => void } = {};

  setActions(actions: { reconnect?: () => void; logout?: () => void }): void {
    this.actions = actions;
  }

  reconnect = (): void => this.actions.reconnect?.();
  logout = (): void => this.actions.logout?.();

  onPreset(fn: (p: PresetName) => void): void {
    this.presetListener = fn;
  }

  requestPreset = (p: PresetName): void => {
    this.presetListener?.(p);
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
