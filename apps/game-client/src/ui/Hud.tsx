import { useSyncExternalStore } from "react";
import { PRESET_NAMES, PRESETS, type PresetName } from "../engine/graphics";
import type { HudStore } from "./hudStore";
import { InventoryPanel, ShopPanel, StaminaBar, Toasts } from "./EconomyUi";
import { Dialogue, JobPanel, taka, Toast } from "./MissionUi";

const STATE_LABEL: Record<string, string> = {
  loading: "Loading",
  connecting: "Connecting",
  handshaking: "Handshaking",
  connected: "Connected",
  reconnecting: "Reconnecting",
  replaced: "Signed in elsewhere",
  signed_out: "Signed out",
  closed: "Disconnected",
  error: "Error",
};

const BAD = new Set(["error", "closed", "replaced", "signed_out"]);

export function Hud({ store }: { store: HudStore }) {
  const s = useSyncExternalStore(store.subscribe, store.get);
  const ok = s.connection === "connected";
  return (
    <>
      <div className="hud" aria-live="polite">
        <div className={`status ${ok ? "ok" : BAD.has(s.connection) ? "bad" : "wait"}`}>
          <span className="dot" />
          {STATE_LABEL[s.connection] ?? s.connection}
          {s.detail && !ok ? <span className="detail"> — {s.detail}</span> : null}
        </div>
        <dl>
          <dt>Player</dt>
          <dd>{s.playerName ?? s.playerId ?? "—"}</dd>
          <dt>FPS</dt>
          <dd>{Number.isFinite(s.fps) && s.fps > 0 ? s.fps.toFixed(0) : "—"}</dd>
          <dt>Server tick</dt>
          <dd>{s.serverTick ?? "—"}</dd>
          <dt>RTT</dt>
          <dd>{s.rttMs === null ? "—" : `${s.rttMs.toFixed(0)} ms`}</dd>
          <dt>Time</dt>
          <dd>{s.clock ?? "—"}</dd>
          <dt>Players</dt>
          <dd>{s.players}</dd>
          <dt>People</dt>
          <dd>{s.npcs}</dd>
          <dt>Renderer</dt>
          <dd>{s.renderer}</dd>
          <dt>Render</dt>
          <dd>{Math.round(s.renderScale * 100)}%</dd>
          <dt>Anim</dt>
          <dd>{s.anim}</dd>
          {s.mapName ? (
            <>
              <dt>Map</dt>
              <dd>{s.mapName}</dd>
              <dt>Chunks</dt>
              <dd>{s.chunks}</dd>
            </>
          ) : null}
          {s.lagMs > 0 ? (
            <>
              <dt>Sim. lag</dt>
              <dd>{s.lagMs} ms</dd>
              <dt>Correction</dt>
              <dd>{(s.correctionM * 100).toFixed(1)} cm</dd>
            </>
          ) : null}
        </dl>
      </div>
      {s.preset ? (
        <label className="gfx">
          Graphics
          <select value={s.preset} onChange={(e) => store.requestPreset(e.target.value as PresetName)}>
            {PRESET_NAMES.map((n) => (
              <option key={n} value={n}>
                {PRESETS[n].label}
              </option>
            ))}
          </select>
        </label>
      ) : null}
      {s.playerName ? (
        <div className="account">
          <span className="who">
            {s.playerName}
            {s.guest ? <span className="badge">guest</span> : null}
          </span>
          {s.purse ? (
            <span className="wallet" title={`${s.wallet?.completed ?? 0} jobs completed`}>
              {taka(s.purse.balance)} · {s.wallet?.completed ?? 0} jobs
            </span>
          ) : null}
          <button type="button" onClick={store.toggleInventory} title="Inventory (I)">
            Bag
          </button>
          <button type="button" onClick={store.logout}>
            {s.guest ? "Leave" : "Sign out"}
          </button>
        </div>
      ) : null}
      {s.connection === "replaced" ? (
        <div className="notice" role="alertdialog" aria-label="Session replaced">
          <p>This account is now playing in another tab or on another device.</p>
          <button type="button" onClick={store.reconnect}>
            Play here instead
          </button>
        </div>
      ) : null}
      {s.connection === "signed_out" ? (
        <div className="notice" role="alertdialog" aria-label="Signed out">
          <p>Your session has ended. Sign in again to keep playing.</p>
          <button type="button" onClick={() => window.location.reload()}>
            Sign in
          </button>
        </div>
      ) : null}
      <StaminaBar s={s} />
      <ShopPanel s={s} store={store} />
      <InventoryPanel s={s} store={store} />
      <Toasts s={s} />
      <JobPanel s={s} store={store} />
      <Dialogue s={s} store={store} />
      <Toast s={s} />
      {s.speedKmh !== null ? <div className="speedo">{Math.round(s.speedKmh)} km/h</div> : null}
      {s.prompt ? <div className="prompt">{s.prompt}</div> : null}
      {s.attribution ? (
        <a className="attribution" href="https://www.openstreetmap.org/copyright" target="_blank" rel="noreferrer">
          {s.attribution}
        </a>
      ) : null}
      {!s.pointerLocked && ok ? (
        <div className="hint">Click to look around · WASD move · Shift sprint · Space jump · E drive · F talk · I bag · Wheel zoom · Esc release mouse</div>
      ) : null}
    </>
  );
}
