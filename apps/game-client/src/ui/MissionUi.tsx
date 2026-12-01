// Mission UI: giver dialogue, the active job panel and outcome toasts.
import { useEffect, useState } from "react";
import type { MissionKind } from "@hyper-dhaka/game-types";
import { formatDistance } from "../mission/marker";
import type { HudState, HudStore } from "./hudStore";

const KIND: Record<MissionKind, string> = { delivery: "Delivery", passenger: "Ride", errand: "Errand" };
const NOTICE_MS = 6000;

export function taka(n: number): string {
  return `৳${n.toLocaleString("en-IN")}`;
}

export function clock(seconds: number): string {
  const s = Math.max(0, Math.ceil(seconds));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

export function Dialogue({ s, store }: { s: HudState; store: HudStore }) {
  const d = s.dialogue;
  useEffect(() => {
    if (!d) return;
    const key = (e: KeyboardEvent) => {
      const n = Number(e.key);
      if (Number.isInteger(n) && n >= 1 && n <= d.offers.length) store.accept(d.offers[n - 1]!.id);
      else if (e.key === "Escape") store.decline();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [d, store]);
  if (!d) return null;
  return (
    <div className="dialogue" role="dialog" aria-label={`Talking to ${d.name}`}>
      <h2>{d.name}</h2>
      <p className="greeting">“{d.greeting}”</p>
      {d.offers.length > 0 ? (
        <ul>
          {d.offers.map((o, i) => (
            <li key={o.id}>
              <div className="offer-head">
                <span className="tag">{KIND[o.kind]}</span>
                <b>
                  {i + 1}. {o.title}
                </b>
                <span className="reward">{taka(o.reward)}</span>
              </div>
              <p>{o.summary}</p>
              <div className="offer-foot">
                <span>
                  {formatDistance(o.distanceM)}
                  {o.timeLimitS != null ? ` · ${clock(o.timeLimitS)} limit` : " · no time limit"}
                </span>
                <button type="button" onClick={() => store.accept(o.id)}>
                  Accept ({i + 1})
                </button>
              </div>
            </li>
          ))}
        </ul>
      ) : null}
      <button type="button" className="close" onClick={store.decline}>
        Close (Esc)
      </button>
    </div>
  );
}

export function JobPanel({ s, store }: { s: HudState; store: HudStore }) {
  const j = s.job;
  if (!j) return null;
  const urgent = j.secondsLeft !== null && j.secondsLeft < 20;
  return (
    <div className="job" aria-live="polite">
      <div className="job-head">
        <span className="tag">{KIND[j.kind]}</span>
        <b>{j.title}</b>
      </div>
      <ol>
        {j.stages.map((st, i) => (
          <li key={i} className={st.done ? "done" : st.current ? "current" : ""}>
            {st.text}
          </li>
        ))}
      </ol>
      <div className="job-meta">
        {j.distanceM !== null ? <span>{formatDistance(j.distanceM)}</span> : null}
        {j.secondsLeft !== null ? <span className={urgent ? "urgent" : ""}>⏱ {clock(j.secondsLeft)}</span> : null}
        <span>
          {taka(j.reward)}
          {j.bonus > 0 ? ` +${taka(j.bonus)} if quick` : ""}
        </span>
      </div>
      {j.cargo ? <div className="cargo">Carrying: {j.cargo}</div> : null}
      <button type="button" onClick={store.abandon}>
        Abandon
      </button>
    </div>
  );
}

export function Toast({ s }: { s: HudState }) {
  const n = s.notice;
  const [now, setNow] = useState(() => performance.now());
  useEffect(() => {
    if (!n) return;
    const t = window.setTimeout(() => setNow(performance.now()), NOTICE_MS);
    return () => window.clearTimeout(t);
  }, [n]);
  if (!n || now - n.at > NOTICE_MS) return null;
  return (
    <div className={`toast ${n.outcome}`} role="status">
      <b>{n.outcome === "completed" ? "Job done" : n.outcome === "failed" ? "Job failed" : "Job abandoned"}</b>
      <span>
        {n.title} — {n.text}
      </span>
      {n.paid > 0 ? <span className="paid">+{taka(n.paid)}</span> : null}
    </div>
  );
}
