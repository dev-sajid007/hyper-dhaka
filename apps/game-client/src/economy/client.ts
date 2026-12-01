// Client-side economy helpers: outfit colours, the sprint gate that mirrors
// the server's stamina rule (so prediction does not mispredict sprinting),
// and vehicle prompts for owned cars.
import { Color3 } from "@babylonjs/core";
import type { ItemDef, Outfit } from "@hyper-dhaka/game-types";
import type { Palette } from "../player/humanoid";

/** Must match `SPRINT_RECOVER` in crates/game-economy. */
export const SPRINT_RECOVER = 15;

/** Palette with bought clothing applied over the default look. */
export function outfitPalette(base: Palette, outfit: Outfit | null | undefined, catalog: Map<string, ItemDef>): Palette {
  const colour = (id: string | null | undefined) => {
    const c = id ? catalog.get(id)?.colour : null;
    return c ? Color3.FromArray(c) : null;
  };
  return {
    ...base,
    shirt: colour(outfit?.shirt) ?? base.shirt,
    pants: colour(outfit?.trousers) ?? base.pants,
  };
}

export function outfitKey(outfit: Outfit | null | undefined): string {
  return `${outfit?.shirt ?? ""}|${outfit?.trousers ?? ""}`;
}

/** Sprinting allowed? Out of breath at 0 until stamina is back to 15. */
export class StaminaGate {
  private exhausted = false;

  update(stamina: number): void {
    if (stamina <= 0.5) this.exhausted = true;
    else if (stamina >= SPRINT_RECOVER) this.exhausted = false;
  }

  get allows(): boolean {
    return !this.exhausted;
  }
}

/** E-prompt for a vehicle in reach. */
export function vehiclePrompt(label: string, owned: boolean, mine: boolean): string {
  if (owned && !mine) return `Locked — someone else's ${label}`;
  return mine ? `E — Drive your ${label}` : `E — Drive ${label}`;
}
