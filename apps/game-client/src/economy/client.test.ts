import { Color3 } from "@babylonjs/core";
import type { ItemDef } from "@hyper-dhaka/game-types";
import { describe, expect, it } from "vitest";
import { outfitKey, outfitPalette, StaminaGate, vehiclePrompt } from "./client";

const base = {
  shirt: new Color3(1, 1, 1),
  pants: new Color3(0, 0, 0),
  skin: new Color3(0.6, 0.4, 0.3),
  shoes: new Color3(0.1, 0.1, 0.1),
  hair: new Color3(0, 0, 0),
};
const catalog = new Map<string, ItemDef>([
  ["shirt-maroon", { id: "shirt-maroon", name: "Maroon", kind: "shirt", price: 350, stamina: 0, colour: [0.5, 0.1, 0.1], vehicle: null }],
]);

describe("client economy helpers", () => {
  it("applies bought clothing over the default look", () => {
    const p = outfitPalette(base, { shirt: "shirt-maroon", trousers: null }, catalog);
    expect(p.shirt.r).toBeCloseTo(0.5);
    expect(p.pants).toBe(base.pants);
    expect(outfitPalette(base, null, catalog)).toEqual(base);
    expect(outfitKey({ shirt: "a", trousers: null })).not.toBe(outfitKey(null));
  });

  it("mirrors the server's out-of-breath rule", () => {
    const g = new StaminaGate();
    g.update(40);
    expect(g.allows).toBe(true);
    g.update(0);
    expect(g.allows).toBe(false);
    g.update(10);
    expect(g.allows).toBe(false);
    g.update(15);
    expect(g.allows).toBe(true);
  });

  it("words vehicle prompts", () => {
    expect(vehiclePrompt("CNG", true, false)).toContain("Locked");
    expect(vehiclePrompt("CNG", true, true)).toBe("E — Drive your CNG");
    expect(vehiclePrompt("car", false, false)).toBe("E — Drive car");
  });
});
