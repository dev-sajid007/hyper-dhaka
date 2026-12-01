import { useSyncExternalStore } from "react";
import { PRESET_NAMES, PRESETS, type PresetName } from "../engine/graphics";
import type { HudStore } from "./hudStore";

const STATE_LABEL: Record<string, string> = {
  loading: "Loading",
  connecting: "Connecting",
  handshaking: "Handshaking",
  connected: "Connected",
  closed: "Disconnected",
  error: "Error",
};

export function Hud({ store }: { store: HudStore }) {
  const s = useSyncExternalStore(store.subscribe, store.get);
  const ok = s.connection === "connected";
  return (
    <>
      <div className="hud" aria-live="polite">
        <div className={`status ${ok ? "ok" : s.connection === "error" || s.connection === "closed" ? "bad" : "wait"}`}>
          <span className="dot" />
          {STATE_LABEL[s.connection] ?? s.connection}
          {s.detail && !ok ? <span className="detail"> — {s.detail}</span> : null}
        </div>
        <dl>
          <dt>Player</dt>
          <dd>{s.playerId ?? "—"}</dd>
          <dt>FPS</dt>
          <dd>{Number.isFinite(s.fps) && s.fps > 0 ? s.fps.toFixed(0) : "—"}</dd>
          <dt>Server tick</dt>
          <dd>{s.serverTick ?? "—"}</dd>
          <dt>RTT</dt>
          <dd>{s.rttMs === null ? "—" : `${s.rttMs.toFixed(0)} ms`}</dd>
          <dt>Players</dt>
          <dd>{s.players}</dd>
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
      {s.speedKmh !== null ? <div className="speedo">{Math.round(s.speedKmh)} km/h</div> : null}
      {s.prompt ? <div className="prompt">{s.prompt}</div> : null}
      {s.attribution ? (
        <a className="attribution" href="https://www.openstreetmap.org/copyright" target="_blank" rel="noreferrer">
          {s.attribution}
        </a>
      ) : null}
      {!s.pointerLocked && ok ? (
        <div className="hint">Click to look around · WASD move · Shift sprint · Space jump · E drive · Wheel zoom · Esc release mouse</div>
      ) : null}
    </>
  );
}
