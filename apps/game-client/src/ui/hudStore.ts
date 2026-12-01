// Tiny external store bridging the game loop to React. The game publishes at
// a low rate (a few Hz); React never runs inside the per-frame loop.
import type { PresetName } from "../engine/graphics";
import type { GiverDialogue, MissionKind, MissionNotice } from "@hyper-dhaka/game-types";
import type { ConnectionState } from "../network/connection";

/** The active job as the HUD shows it. */
export interface JobView {
  kind: MissionKind;
  title: string;
  stages: { text: string; done: boolean; current: boolean }[];
  distanceM: number | null;
  secondsLeft: number | null;
  reward: number;
  bonus: number;
  cargo: string | null;
}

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
  /** Mission totals: jobs completed and taka earned. */
  wallet: { completed: number; earned: number } | null;
  job: JobView | null;
  dialogue: GiverDialogue | null;
  notice: (MissionNotice & { at: number }) | null;
}

export interface HudActions {
  reconnect?: () => void;
  logout?: () => void;
  accept?: (offer: number) => void;
  decline?: () => void;
  abandon?: () => void;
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
    wallet: null,
    job: null,
    dialogue: null,
    notice: null,
  };
  private presetListener: ((p: PresetName) => void) | null = null;
  private actions: HudActions = {};

  setActions(actions: HudActions): void {
    this.actions = actions;
  }

  reconnect = (): void => this.actions.reconnect?.();
  logout = (): void => this.actions.logout?.();
  accept = (offer: number): void => this.actions.accept?.(offer);
  decline = (): void => this.actions.decline?.();
  abandon = (): void => this.actions.abandon?.();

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
