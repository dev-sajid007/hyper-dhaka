import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { ItemDef } from "@hyper-dhaka/game-types";
import { describe, expect, it } from "vitest";
import { InventoryPanel, ShopPanel, StaminaBar, Toasts } from "./EconomyUi";
import { HudStore } from "./hudStore";

const catalog: ItemDef[] = [
  { id: "cha", name: "Cha", kind: "food", price: 15, stamina: 20, colour: null, vehicle: null },
  { id: "shirt-sky", name: "Sky shirt", kind: "shirt", price: 350, stamina: 0, colour: [0.5, 0.7, 0.9], vehicle: null },
  { id: "vehicle-car", name: "Compact car", kind: "vehicle", price: 45000, stamina: 0, colour: null, vehicle: "car" },
];

function store(): HudStore {
  const s = new HudStore();
  s.set({
    catalog,
    purse: {
      balance: 400,
      inventory: [
        { item: "cha", qty: 3 },
        { item: "shirt-sky", qty: 1 },
      ],
      outfit: { shirt: "shirt-sky", trousers: null },
      stamina: 12,
      vehicles: [{ id: "v1", model: "cng", colour: 2, entity: null }],
      persistent: false,
    },
  });
  return s;
}

describe("economy UI", () => {
  it("shop lists prices, disables what you cannot afford and marks owned clothes", () => {
    const s = store();
    const bought: [string, number][] = [];
    s.setActions({ buy: (item, qty) => bought.push([item, qty]) });
    s.set({ shop: { shop: 0, name: "Tea stall", kind: "teaStall", items: ["cha", "shirt-sky", "vehicle-car"] } });
    const html = renderToStaticMarkup(createElement(ShopPanel, { s: s.get(), store: s }));
    expect(html).toContain("Tea stall");
    expect(html).toContain("৳400");
    expect(html).toContain("+20 stamina");
    expect(html).toContain("Owned");
    expect(html).toMatch(/৳45,000<\/span><button type="button" disabled="">Buy/);
    s.buy("cha", 5);
    expect(bought).toEqual([["cha", 5]]);
  });

  it("inventory offers eat, wear / take off and call", () => {
    const s = store();
    expect(renderToStaticMarkup(createElement(InventoryPanel, { s: s.get(), store: s }))).toBe("");
    s.toggleInventory();
    const html = renderToStaticMarkup(createElement(InventoryPanel, { s: s.get(), store: s }));
    expect(html).toContain("Cha × 3");
    expect(html).toContain("Eat");
    expect(html).toContain("Take off");
    expect(html).toContain("Your CNG");
    expect(html).toContain("Call");
    expect(html).toContain("Guest");
  });

  it("stamina bar and toasts", () => {
    const s = store();
    expect(renderToStaticMarkup(createElement(StaminaBar, { s: s.get() }))).toContain('class="stamina low"');
    s.pushToast("Bought Cha", "good");
    expect(renderToStaticMarkup(createElement(Toasts, { s: s.get() }))).toContain("Bought Cha");
  });
});
