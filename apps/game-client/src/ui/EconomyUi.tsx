// Economy UI: stamina bar, shop panel, inventory (I) and toasts.
import { useEffect, useState } from "react";
import type { ItemDef } from "@hyper-dhaka/game-types";
import type { HudState, HudStore } from "./hudStore";
import { taka } from "./MissionUi";

const KIND_LABEL: Record<string, string> = { food: "Food", shirt: "Shirt", trousers: "Trousers", vehicle: "Vehicle" };
const MODEL_LABEL: Record<string, string> = { car: "Car", cng: "CNG", bus: "Bus" };

function byId(catalog: ItemDef[]): Map<string, ItemDef> {
  return new Map(catalog.map((i) => [i.id, i]));
}

export function StaminaBar({ s }: { s: HudState }) {
  if (!s.purse) return null;
  const pct = Math.max(0, Math.min(100, s.purse.stamina));
  return (
    <div className={`stamina ${pct < 15 ? "low" : ""}`} title={`Stamina ${pct.toFixed(0)}`}>
      <div className="fill" style={{ width: `${pct}%` }} />
    </div>
  );
}

export function ShopPanel({ s, store }: { s: HudState; store: HudStore }) {
  const shop = s.shop;
  useEffect(() => {
    if (!shop) return;
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") store.closeShop();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [shop, store]);
  if (!shop) return null;
  const items = byId(s.catalog);
  const balance = s.purse?.balance ?? 0;
  const owned = new Set(s.purse?.inventory.map((e) => e.item) ?? []);
  return (
    <div className="panel shop" role="dialog" aria-label={shop.name}>
      <h2>
        {shop.name} <span className="balance">{taka(balance)}</span>
      </h2>
      <ul>
        {shop.items.map((id) => {
          const it = items.get(id);
          if (!it) return null;
          const clothing = it.kind === "shirt" || it.kind === "trousers";
          const have = clothing && owned.has(id);
          return (
            <li key={id}>
              {it.colour ? <span className="swatch" style={{ background: rgb(it.colour) }} /> : null}
              <span className="name">{it.name}</span>
              {it.kind === "food" ? <span className="effect">+{it.stamina} stamina</span> : null}
              <span className="price">{taka(it.price)}</span>
              {have ? (
                <span className="owned">Owned</span>
              ) : (
                <button type="button" disabled={it.price > balance} onClick={() => store.buy(id, 1)}>
                  Buy
                </button>
              )}
              {it.kind === "food" ? (
                <button type="button" disabled={it.price * 5 > balance} onClick={() => store.buy(id, 5)}>
                  ×5
                </button>
              ) : null}
            </li>
          );
        })}
      </ul>
      <button type="button" className="close" onClick={store.closeShop}>
        Close (Esc)
      </button>
    </div>
  );
}

function rgb(c: [number, number, number]): string {
  return `rgb(${c.map((v) => Math.round(Math.pow(v, 1 / 2.2) * 255)).join(",")})`;
}

export function InventoryPanel({ s, store }: { s: HudState; store: HudStore }) {
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.code === "KeyI" && !e.repeat) store.toggleInventory();
      else if (e.key === "Escape" && store.get().inventoryOpen) store.toggleInventory();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [store]);
  const p = s.purse;
  if (!s.inventoryOpen || !p) return null;
  const items = byId(s.catalog);
  return (
    <div className="panel inventory" role="dialog" aria-label="Inventory">
      <h2>
        Inventory <span className="balance">{taka(p.balance)}</span>
      </h2>
      {!p.persistent ? <p className="note">Guest: your money and things last for this session only.</p> : null}
      {p.inventory.length === 0 && p.vehicles.length === 0 ? <p className="note">Nothing yet. Shops are near the spawn.</p> : null}
      <ul>
        {p.inventory.map(({ item, qty }) => {
          const it = items.get(item);
          if (!it) return null;
          const worn = p.outfit.shirt === item || p.outfit.trousers === item;
          return (
            <li key={item}>
              {it.colour ? <span className="swatch" style={{ background: rgb(it.colour) }} /> : null}
              <span className="name">
                {it.name}
                {qty > 1 ? ` × ${qty}` : ""}
              </span>
              <span className="effect">{KIND_LABEL[it.kind]}</span>
              {it.kind === "food" ? (
                <button type="button" onClick={() => store.useItem(item)}>
                  Eat
                </button>
              ) : (
                <button type="button" onClick={() => store.equip(item)}>
                  {worn ? "Take off" : "Wear"}
                </button>
              )}
            </li>
          );
        })}
        {p.vehicles.map((v) => (
          <li key={v.id}>
            <span className="name">Your {MODEL_LABEL[v.model] ?? v.model}</span>
            <span className="effect">{v.entity != null ? "parked nearby" : "in the garage"}</span>
            <button type="button" onClick={() => store.callVehicle(v.id)}>
              Call
            </button>
          </li>
        ))}
      </ul>
      <button type="button" className="close" onClick={store.toggleInventory}>
        Close (I)
      </button>
    </div>
  );
}

export function Toasts({ s }: { s: HudState }) {
  const [, tick] = useState(0);
  useEffect(() => {
    if (s.toasts.length === 0) return;
    const t = window.setInterval(() => tick((n) => n + 1), 1000);
    return () => window.clearInterval(t);
  }, [s.toasts]);
  const now = performance.now();
  const live = s.toasts.filter((t) => now - t.at < 5000);
  if (live.length === 0) return null;
  return (
    <div className="toasts" aria-live="polite">
      {live.map((t) => (
        <div key={t.id} className={`chip ${t.tone}`}>
          {t.text}
        </div>
      ))}
    </div>
  );
}
