import type { PublicConfig } from "@hyper-dhaka/game-types";
import type { LatencySimulation } from "./connection";

export interface ClientSettings {
  wsUrl: string;
  apiBase: string;
  latency: LatencySimulation;
  forceWebGL: boolean;
}

function num(params: URLSearchParams, key: string): number {
  const v = Number(params.get(key) ?? 0);
  return Number.isFinite(v) && v > 0 ? Math.min(v, 2000) : 0;
}

/** Settings from `VITE_WS_URL` and query params (`?lag=150&jitter=30&engine=webgl`). */
export function clientSettings(): ClientSettings {
  const params = new URLSearchParams(window.location.search);
  const wsUrl = params.get("ws") ?? import.meta.env.VITE_WS_URL ?? "ws://localhost:8080/ws";
  const u = new URL(wsUrl);
  u.protocol = u.protocol === "wss:" ? "https:" : "http:";
  u.pathname = "";
  return {
    wsUrl,
    apiBase: u.origin,
    latency: { lagMs: num(params, "lag"), jitterMs: num(params, "jitter") },
    forceWebGL: params.get("engine") === "webgl",
  };
}

export async function fetchPublicConfig(apiBase: string): Promise<PublicConfig> {
  const res = await fetch(`${apiBase}/api/v1/config`);
  if (!res.ok) throw new Error(`GET /api/v1/config failed: ${res.status}`);
  return (await res.json()) as PublicConfig;
}
