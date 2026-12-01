// Third-person orbit camera with collision. The boom (pivot → camera) is
// shortened instantly when geometry blocks it and eased back out afterwards,
// so the view never clips into walls but also does not pop on release.
import { Ray, Vector3, type AbstractMesh, type Scene, type UniversalCamera } from "@babylonjs/core";
import type { Obstacle } from "@hyper-dhaka/game-types";
import type { CollisionPrism, CollisionWorld } from "./movement";
import { polygonQuery } from "./movement";

export const MIN_DISTANCE = 1.6;
export const MAX_DISTANCE = 9;
/** Gap kept between the camera and whatever blocks the boom (m). */
export const COLLISION_PADDING = 0.25;
/** Closest the camera may get to the pivot before collision stops shortening it. */
export const MIN_BOOM = 0.4;
const RECOVER_RATE = 4;
const PIVOT_HEIGHT = 1.55;
const PIVOT_Y_SMOOTHING = 14;
const MIN_CAMERA_HEIGHT = 0.25;

export interface CameraBlocker {
  /** Distance along the boom to the first blocking surface, or null if clear. */
  hit(origin: Vector3, direction: Vector3, length: number): number | null;
}

/**
 * Next boom length. Blocked: snap in to `hit − padding`. Clear: ease out
 * towards the desired distance.
 */
export function nextBoomLength(current: number, desired: number, hit: number | null, dt: number): number {
  const limit = hit === null ? desired : Math.max(MIN_BOOM, Math.min(desired, hit - COLLISION_PADDING));
  if (limit < current) return limit;
  return limit - (limit - current) * Math.exp(-RECOVER_RATE * dt);
}

/** Unit vector from the pivot towards the camera for a camera yaw/pitch. */
export function boomDirection(yaw: number, pitch: number): Vector3 {
  // The camera looks along (−sin yaw, ·, −cos yaw); it sits behind and above.
  const cp = Math.cos(pitch);
  return new Vector3(Math.sin(yaw) * cp, Math.sin(pitch), Math.cos(yaw) * cp);
}

type V = { x: number; y: number; z: number };

/** Entry distance of a ray into an axis-aligned box, or null. */
export function rayBox(o: V, d: V, b: Obstacle, maxT: number): number | null {
  let t0 = 0;
  let t1 = maxT;
  for (const [oc, dc, c, h] of [
    [o.x, d.x, b.center.x, b.halfExtents.x],
    [o.y, d.y, b.center.y, b.halfExtents.y],
    [o.z, d.z, b.center.z, b.halfExtents.z],
  ] as const) {
    if (Math.abs(dc) < 1e-12) {
      if (oc < c - h || oc > c + h) return null;
      continue;
    }
    let a = (c - h - oc) / dc;
    let bb = (c + h - oc) / dc;
    if (a > bb) [a, bb] = [bb, a];
    t0 = Math.max(t0, a);
    t1 = Math.min(t1, bb);
    if (t0 > t1) return null;
  }
  return t0 > 0 ? t0 : null;
}

/** Entry distance of a ray into an extruded footprint, or null. */
export function rayPrism(o: V, d: V, p: CollisionPrism, maxT: number): number | null {
  let best: number | null = null;
  const consider = (t: number) => {
    if (t > 1e-6 && t <= maxT && (best === null || t < best)) best = t;
  };
  // Caps.
  for (const y of [p.top, p.base]) {
    if (Math.abs(d.y) < 1e-12) continue;
    const t = (y - o.y) / d.y;
    if (t <= 0 || t > maxT) continue;
    if (polygonQuery(p.footprint, o.x + d.x * t, o.z + d.z * t).inside) consider(t);
  }
  // Walls.
  const n = p.footprint.length;
  for (let i = 0, j = n - 1; i < n; j = i++) {
    const [ax, az] = p.footprint[j]!;
    const [bx, bz] = p.footprint[i]!;
    const ex = bx - ax;
    const ez = bz - az;
    const den = d.x * ez - d.z * ex;
    if (Math.abs(den) < 1e-12) continue;
    const wx = ax - o.x;
    const wz = az - o.z;
    const t = (wx * ez - wz * ex) / den;
    const s = (wx * d.z - wz * d.x) / den;
    if (s < 0 || s > 1 || t <= 0) continue;
    const y = o.y + d.y * t;
    if (y >= p.base && y <= p.top) consider(t);
  }
  return best;
}

/** Camera blocker against the same static geometry the movement model uses. */
export class CollisionBlocker implements CameraBlocker {
  constructor(private readonly world: () => CollisionWorld) {}

  hit(origin: Vector3, direction: Vector3, length: number): number | null {
    const w = this.world();
    let best: number | null = direction.y < -1e-9 ? Math.min(-origin.y / direction.y, Infinity) : null;
    if (best !== null && best > length) best = null;
    const take = (t: number | null) => {
      if (t !== null && (best === null || t < best)) best = t;
    };
    for (const o of w.obstacles) take(rayBox(origin, direction, o, length));
    const ex = origin.x + direction.x * length;
    const ez = origin.z + direction.z * length;
    const [minX, maxX] = [Math.min(origin.x, ex), Math.max(origin.x, ex)];
    const [minZ, maxZ] = [Math.min(origin.z, ez), Math.max(origin.z, ez)];
    for (const p of w.prisms ?? []) {
      if (p.maxX < minX || p.minX > maxX || p.maxZ < minZ || p.minZ > maxZ) continue;
      take(rayPrism(origin, direction, p, length));
    }
    return best;
  }
}

export class SceneBlocker implements CameraBlocker {
  constructor(
    private readonly scene: Scene,
    private readonly predicate: (m: AbstractMesh) => boolean,
  ) {}

  hit(origin: Vector3, direction: Vector3, length: number): number | null {
    const pick = this.scene.pickWithRay(new Ray(origin, direction, length), this.predicate);
    return pick?.hit ? pick.distance : null;
  }
}

export class OrbitCamera {
  distance = 5;
  private boom = 5;
  private pivotY: number | null = null;
  private readonly pivot = new Vector3();

  constructor(
    private readonly camera: UniversalCamera,
    private readonly blocker: CameraBlocker,
  ) {}

  zoom(delta: number): void {
    this.distance = Math.min(MAX_DISTANCE, Math.max(MIN_DISTANCE, this.distance * Math.exp(delta)));
  }

  get boomLength(): number {
    return this.boom;
  }

  update(target: { x: number; y: number; z: number }, yaw: number, pitch: number, dt: number): void {
    // Smooth vertical follow hides step-ups and landing dips; horizontal stays locked.
    const y = target.y + PIVOT_HEIGHT;
    this.pivotY = this.pivotY === null ? y : y + (this.pivotY - y) * Math.exp(-PIVOT_Y_SMOOTHING * dt);
    this.pivot.set(target.x, this.pivotY, target.z);

    const dir = boomDirection(yaw, pitch);
    const hit = this.blocker.hit(this.pivot, dir, this.distance + COLLISION_PADDING);
    this.boom = nextBoomLength(this.boom, this.distance, hit, dt);

    const pos = this.pivot.add(dir.scale(this.boom));
    pos.y = Math.max(pos.y, MIN_CAMERA_HEIGHT);
    this.camera.position.copyFrom(pos);
    this.camera.setTarget(this.pivot);
  }
}
