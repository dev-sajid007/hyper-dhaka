// Snapshot interpolation for remote entities, plus a server-clock estimate.
import type { EntityState, Quat, Vec3 } from "@hyper-dhaka/game-types";

interface Sample {
  t: number;
  position: Vec3;
  rotation: Quat;
  velocity: Vec3;
}

/** Maximum extrapolation beyond the newest sample (ms). */
const MAX_EXTRAPOLATION_MS = 100;
/** Samples older than this behind render time are discarded (ms). */
const KEEP_MS = 1000;

const lerp = (a: number, b: number, t: number) => a + (b - a) * t;

export function slerp(a: Quat, b: Quat, t: number): Quat {
  let bx = b.x;
  let by = b.y;
  let bz = b.z;
  let bw = b.w;
  let dot = a.x * bx + a.y * by + a.z * bz + a.w * bw;
  if (dot < 0) {
    dot = -dot;
    bx = -bx;
    by = -by;
    bz = -bz;
    bw = -bw;
  }
  let s0: number;
  let s1: number;
  if (dot > 0.9995) {
    s0 = 1 - t;
    s1 = t;
  } else {
    const th = Math.acos(dot);
    const sin = Math.sin(th);
    s0 = Math.sin((1 - t) * th) / sin;
    s1 = Math.sin(t * th) / sin;
  }
  const q = { x: s0 * a.x + s1 * bx, y: s0 * a.y + s1 * by, z: s0 * a.z + s1 * bz, w: s0 * a.w + s1 * bw };
  const n = Math.hypot(q.x, q.y, q.z, q.w) || 1;
  return { x: q.x / n, y: q.y / n, z: q.z / n, w: q.w / n };
}

export class InterpolationBuffer {
  private samples: Sample[] = [];

  push(serverTimeMs: number, e: EntityState): void {
    const last = this.samples[this.samples.length - 1];
    if (last && serverTimeMs <= last.t) return;
    this.samples.push({ t: serverTimeMs, position: e.position, rotation: e.rotation, velocity: e.velocity });
  }

  get size(): number {
    return this.samples.length;
  }

  sample(renderTimeMs: number): { position: Vec3; rotation: Quat } | null {
    const s = this.samples;
    if (s.length === 0) return null;
    while (s.length > 2 && s[1]!.t < renderTimeMs - KEEP_MS) s.shift();

    const first = s[0]!;
    if (renderTimeMs <= first.t) return { position: first.position, rotation: first.rotation };
    for (let i = 0; i < s.length - 1; i++) {
      const a = s[i]!;
      const b = s[i + 1]!;
      if (renderTimeMs >= a.t && renderTimeMs <= b.t) {
        const t = (renderTimeMs - a.t) / (b.t - a.t);
        return {
          position: {
            x: lerp(a.position.x, b.position.x, t),
            y: lerp(a.position.y, b.position.y, t),
            z: lerp(a.position.z, b.position.z, t),
          },
          rotation: slerp(a.rotation, b.rotation, t),
        };
      }
    }
    const last = s[s.length - 1]!;
    const ahead = Math.min(renderTimeMs - last.t, MAX_EXTRAPOLATION_MS) / 1000;
    return {
      position: {
        x: last.position.x + last.velocity.x * ahead,
        y: Math.max(0, last.position.y + last.velocity.y * ahead),
        z: last.position.z + last.velocity.z * ahead,
      },
      rotation: last.rotation,
    };
  }
}

/**
 * Estimates `serverTime - localTime` from snapshot arrivals. Tracks the
 * smallest observed delay (fastest arrival) with slow upward drift so jitter
 * spikes do not pull the render clock around.
 */
export class ServerClock {
  private offset: number | null = null;

  observe(serverTimeMs: number, localNowMs: number): void {
    const sample = serverTimeMs - localNowMs;
    if (this.offset === null || Math.abs(sample - this.offset) > 1000) {
      this.offset = sample;
    } else if (sample > this.offset) {
      this.offset = sample;
    } else {
      this.offset += (sample - this.offset) * 0.01;
    }
  }

  now(localNowMs: number): number | null {
    return this.offset === null ? null : localNowMs + this.offset;
  }
}
