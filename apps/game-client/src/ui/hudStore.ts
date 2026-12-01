// Tiny external store bridging the game loop to React. The game publishes at
// a low rate (a few Hz); React never runs inside the per-frame loop.
import type { PresetName } from "../engine/graphics";
import type {
  GiverDialogue,
  ItemDef,
  MissionKind,
  MissionNotice,
  ShopView,
  ToastTone,
  WalletState,
} from "@hyper-dhaka/game-types";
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
  /** Money, belongings and stamina. */
  purse: WalletState | null;
  /** Shop being talked to. */
  shop: ShopView | null;
  inventoryOpen: boolean;
  toasts: { id: number; text: string; tone: ToastTone; at: number }[];
  catalog: ItemDef[];
  /** Entity ids of the player's own vehicles in the world. */
  myVehicles: number[];
}

export interface HudActions {
  reconnect?: () => void;
  logout?: () => void;
  accept?: (offer: number) => void;
  decline?: () => void;
  abandon?: () => void;
  buy?: (item: string, qty: number) => void;
  useItem?: (item: string) => void;
  equip?: (item: string) => void;
  callVehicle?: (id: string) => void;
  closeShop?: () => void;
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
    purse: null,
    shop: null,
    inventoryOpen: false,
    toasts: [],
    catalog: [],
    myVehicles: [],
  };
  private toastId = 0;

  /** Show a short message (kept for a few seconds by the HUD). */
  pushToast(text: string, tone: ToastTone): void {
    const now = performance.now();
    const toasts = [...this.state.toasts.filter((t) => now - t.at < 5000), { id: ++this.toastId, text, tone, at: now }];
    this.set({ toasts: toasts.slice(-4) });
  }
  private presetListener: ((p: PresetName) => void) | null = null;
  private actions: HudActions = {};

  setActions(actions: HudActions): void {
    this.actions = actions;
  }

  reconnect = (): void => this.actions.reconnect?.();
  logout = (): void => this.actions.logout?.();
  accept = (offer: number): void => this.actions.accept?.(offer);
  buy = (item: string, qty: number): void => this.actions.buy?.(item, qty);
  useItem = (item: string): void => this.actions.useItem?.(item);
  equip = (item: string): void => this.actions.equip?.(item);
  callVehicle = (id: string): void => this.actions.callVehicle?.(id);
  closeShop = (): void => this.actions.closeShop?.();
  toggleInventory = (): void => this.set({ inventoryOpen: !this.state.inventoryOpen });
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
