// Client mirror of crates/game-vehicle: the kinematic bicycle model plus a
// collision approximation for prediction (the server sweeps a capsule; here
// the capsule is a row of circles pushed out of static solids, players and
// other vehicles). `parity.test.ts` replays a server trajectory.
import type { EntityState, Input, VehicleSpec } from "@hyper-dhaka/game-types";
import { polygonQuery, wrapAngle, yawOfQuat, type CollisionWorld } from "../player/movement";

export interface VehicleState {
  x: number;
  z: number;
  yaw: number;
  speed: number;
  steer: number;
}

export interface Controls {
  throttle: number;
  steer: number;
  handbrake: boolean;
}

/** Vehicle footprint used for collisions: centre, facing, capsule radius and half-length. */
export interface VehicleFootprint {
  id: number;
  x: number;
  z: number;
  yaw: number;
  radius: number;
  half: number;
}

export function controlsOf(i: Pick<Input, "moveX" | "moveZ" | "jump">): Controls {
  const c = (v: number) => Math.min(Math.max(v, -1), 1);
  return { throttle: c(i.moveZ), steer: c(i.moveX), handbrake: i.jump };
}

export function capsuleOf(spec: VehicleSpec): { radius: number; half: number } {
  const radius = spec.width / 2;
  return { radius, half: Math.max(0, spec.length / 2 - radius) };
}

export function forward(yaw: number): [number, number] {
  return [-Math.sin(yaw), -Math.cos(yaw)];
}

function toward(v: number, target: number, step: number): number {
  return Math.abs(target - v) <= step ? target : v + step * Math.sign(target - v);
}

export interface Proposal {
  speed: number;
  steer: number;
  yaw: number;
  dx: number;
  dz: number;
}

export function drive(spec: VehicleSpec, k: VehicleState, c: Controls, dt: number): Proposal {
  let s = k.speed;
  const t = c.throttle;
  if (t > 0) s = s < -0.05 ? Math.min(s + spec.brake * t * dt, 0) : s + spec.acceleration * t * dt;
  else if (t < 0) s = s > 0.05 ? Math.max(s + spec.brake * t * dt, 0) : s + spec.acceleration * 0.6 * t * dt;
  else s = toward(s, 0, spec.drag * dt);
  if (c.handbrake) s = toward(s, 0, spec.handbrake * dt);
  s = Math.min(Math.max(s, -spec.maxReverse), spec.maxSpeed);

  const lock = spec.steerMax * (1 - 0.55 * Math.min(Math.abs(s) / spec.maxSpeed, 1));
  const steer = toward(k.steer, -c.steer * lock, spec.steerRate * dt);
  const yawRate = (s / spec.wheelbase) * Math.tan(steer);
  const yaw = k.yaw + yawRate * dt;
  const [fx, fz] = forward(k.yaw + yawRate * dt * 0.5);
  return { speed: s, steer, yaw, dx: fx * s * dt, dz: fz * s * dt };
}

export function settle(prev: VehicleState, p: Proposal, x: number, z: number, yaw: number, dt: number): VehicleState {
  const [fx, fz] = forward(yaw);
  const moved = ((x - prev.x) * fx + (z - prev.z) * fz) / dt;
  const speed = p.speed >= 0 ? Math.min(Math.max(moved, 0), p.speed) : Math.max(Math.min(moved, 0), p.speed);
  return { x, z, yaw: wrapAngle(yaw), speed, steer: p.steer };
}

const CIRCLES = 5;

/** Circle centres approximating the capsule axis. */
function circles(x: number, z: number, yaw: number, half: number): [number, number][] {
  const [fx, fz] = forward(yaw);
  const out: [number, number][] = [];
  for (let i = 0; i < CIRCLES; i++) {
    const t = -half + (2 * half * i) / (CIRCLES - 1);
    out.push([x + fx * t, z + fz * t]);
  }
  return out;
}

/** Closest point to (px, pz) on another vehicle's axis segment. */
function closestOnAxis(v: VehicleFootprint, px: number, pz: number): [number, number] {
  const [fx, fz] = forward(v.yaw);
  const t = Math.min(Math.max((px - v.x) * fx + (pz - v.z) * fz, -v.half), v.half);
  return [v.x + fx * t, v.z + fz * t];
}

/** Push needed to move a circle at (cx, cz) of radius r out of the world, or null. */
function circlePush(world: CollisionWorld, cx: number, cz: number, r: number, selfId: number | null): [number, number] | null {
  let px = 0;
  let pz = 0;
  let hit = false;
  const apply = (qx: number, qz: number, inside: boolean, d: number, need: number) => {
    if (!inside && d >= need) return;
    hit = true;
    const ux = d > 1e-9 ? (cx + px - qx) / d : 1;
    const uz = d > 1e-9 ? (cz + pz - qz) / d : 0;
    const depth = inside ? need + d : need - d;
    const sign = inside ? -1 : 1;
    px += ux * depth * sign;
    pz += uz * depth * sign;
  };
  for (const o of world.obstacles) {
    if (o.center.y - o.halfExtents.y > 1.5) continue;
    const qx = Math.min(Math.max(cx + px, o.center.x - o.halfExtents.x), o.center.x + o.halfExtents.x);
    const qz = Math.min(Math.max(cz + pz, o.center.z - o.halfExtents.z), o.center.z + o.halfExtents.z);
    apply(qx, qz, false, Math.hypot(cx + px - qx, cz + pz - qz), r);
  }
  for (const p of world.prisms ?? []) {
    if (p.base > 1.5 || p.top < 0.3) continue; // overhead decks and kerb-height islands
    const x = cx + px;
    const z = cz + pz;
    if (x < p.minX - r || x > p.maxX + r || z < p.minZ - r || z > p.maxZ + r) continue;
    const h = polygonQuery(p.footprint, x, z);
    apply(h.qx, h.qz, h.inside, h.d, r);
  }
  for (const o of world.players ?? []) {
    apply(o.x, o.z, false, Math.hypot(cx + px - o.x, cz + pz - o.z), r + 0.35);
  }
  for (const v of world.vehicles ?? []) {
    if (v.id === selfId) continue;
    const [qx, qz] = closestOnAxis(v, cx + px, cz + pz);
    apply(qx, qz, false, Math.hypot(cx + px - qx, cz + pz - qz), r + v.radius);
  }
  return hit ? [px, pz] : null;
}

function overlaps(world: CollisionWorld, x: number, z: number, yaw: number, r: number, half: number, selfId: number | null) {
  return circles(x, z, yaw, half).some(([cx, cz]) => circlePush(world, cx, cz, r - 0.02, selfId) !== null);
}

/** One predicted step: model, refuse blocked turns, translate and push out. */
export function stepVehicle(
  spec: VehicleSpec,
  k: VehicleState,
  c: Controls,
  world: CollisionWorld,
  dt: number,
  selfId: number | null,
): VehicleState {
  const { radius, half } = capsuleOf(spec);
  const p = drive(spec, k, c, dt);
  const yaw = overlaps(world, k.x, k.z, p.yaw, radius, half, selfId) ? k.yaw : p.yaw;
  let x = k.x + p.dx;
  let z = k.z + p.dz;
  for (let iter = 0; iter < 3; iter++) {
    let moved = false;
    for (const [cx, cz] of circles(x, z, yaw, half)) {
      const push = circlePush(world, cx, cz, radius, selfId);
      if (push) {
        x += push[0];
        z += push[1];
        moved = true;
      }
    }
    if (!moved) break;
  }
  const limit = world.groundHalfExtent - radius;
  x = Math.min(Math.max(x, -limit), limit);
  z = Math.min(Math.max(z, -limit), limit);
  return settle(k, p, x, z, yaw, dt);
}

export function vehicleStateOf(e: EntityState): VehicleState {
  return {
    x: e.position.x,
    z: e.position.z,
    yaw: yawOfQuat(e.rotation),
    speed: e.vehicle?.speed ?? 0,
    steer: e.vehicle?.steer ?? 0,
  };
}

/** Push a walking player (circle of `r`) out of vehicle capsules. */
export function pushOutOfVehicles(world: CollisionWorld, p: { x: number; z: number }, r: number): void {
  for (const v of world.vehicles ?? []) {
    const [qx, qz] = closestOnAxis(v, p.x, p.z);
    const d = Math.hypot(p.x - qx, p.z - qz);
    const need = r + v.radius;
    if (d >= need) continue;
    const [ux, uz] = d > 1e-9 ? [(p.x - qx) / d, (p.z - qz) / d] : [1, 0];
    p.x = qx + ux * need;
    p.z = qz + uz * need;
  }
}
