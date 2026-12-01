// Client-side mirror of crates/game-player `step_player`, used for local
// prediction. The server sweeps a cylinder with Rapier; here static boxes and
// map prisms are resolved analytically: anything no higher than a step is a
// floor, taller solids push the player's circle footprint out on XZ. `parity.test.ts` replays a
// server-generated trajectory to keep the two in agreement; small edge-case
// differences are corrected by reconciliation.
import type { Input, MovementConfig, Obstacle, Prism } from "@hyper-dhaka/game-types";

/** Extruded footprint prepared for fast queries (bounding box cached). */
export interface CollisionPrism {
  readonly footprint: ReadonlyArray<readonly [number, number]>;
  readonly base: number;
  readonly top: number;
  readonly minX: number;
  readonly maxX: number;
  readonly minZ: number;
  readonly maxZ: number;
}

/** Static geometry the movement model collides with. */
export interface CollisionWorld {
  readonly groundHalfExtent: number;
  readonly obstacles: readonly Obstacle[];
  /** Map prisms from loaded chunks. */
  readonly prisms?: readonly CollisionPrism[];
  /** Other players' feet positions (solid cylinders of the same size). */
  readonly players?: readonly { x: number; y: number; z: number }[];
  /** Vehicle capsules (centre, facing, radius, half-length). */
  readonly vehicles?: readonly { id: number; x: number; z: number; yaw: number; radius: number; half: number }[];
}

export function toCollisionPrism(p: Prism): CollisionPrism {
  let minX = Infinity;
  let maxX = -Infinity;
  let minZ = Infinity;
  let maxZ = -Infinity;
  for (const [x, z] of p.footprint) {
    minX = Math.min(minX, x);
    maxX = Math.max(maxX, x);
    minZ = Math.min(minZ, z);
    maxZ = Math.max(maxZ, z);
  }
  return { footprint: p.footprint, base: p.base, top: p.top, minX, maxX, minZ, maxZ };
}

export interface KinState {
  x: number;
  y: number;
  z: number;
  vx: number;
  vy: number;
  vz: number;
  /** Character facing (radians about +Y, 0 faces −Z). */
  facing: number;
  grounded: boolean;
}

export type MoveInput = Pick<Input, "moveX" | "moveZ" | "yaw" | "jump" | "sprint">;

const INPUT_DEADZONE = 1e-3;
const GROUND_EPS = 0.05;
/** Extra snap distance beyond the step height (matches the Rapier controller). */
const SNAP_EXTRA = 0.05;

export function wrapAngle(a: number): number {
  const tau = Math.PI * 2;
  let r = ((a % tau) + tau) % tau;
  if (r > Math.PI) r -= tau;
  return r;
}

export function turnTowards(from: number, to: number, maxStep: number): number {
  const delta = wrapAngle(to - from);
  if (Math.abs(delta) <= maxStep) return wrapAngle(to);
  return wrapAngle(from + maxStep * Math.sign(delta));
}

/** Facing that looks along the horizontal direction (x, z). */
export function facingOf(x: number, z: number): number {
  return Math.atan2(-x, -z);
}

/** Yaw angle of a +Y rotation quaternion. */
export function yawOfQuat(q: { y: number; w: number }): number {
  return wrapAngle(2 * Math.atan2(q.y, q.w));
}

/** Target horizontal velocity relative to camera yaw (0 looks along −Z; +X is right). */
export function horizontalVelocity(cfg: MovementConfig, input: MoveInput): [number, number] {
  let mx = input.moveX;
  let mz = input.moveZ;
  const len = Math.hypot(mx, mz);
  if (len > 1) {
    mx /= len;
    mz /= len;
  }
  const speed = input.sprint ? cfg.sprintSpeed : cfg.walkSpeed;
  const s = Math.sin(input.yaw);
  const c = Math.cos(input.yaw);
  return [(c * mx - s * mz) * speed, (-s * mx - c * mz) * speed];
}

function approach(vx: number, vz: number, tx: number, tz: number, maxDelta: number): [number, number] {
  const dx = tx - vx;
  const dz = tz - vz;
  const len = Math.hypot(dx, dz);
  if (len <= maxDelta || len <= 1e-7) return [tx, tz];
  const k = maxDelta / len;
  return [vx + dx * k, vz + dz * k];
}

function top(o: Obstacle): number {
  return o.center.y + o.halfExtents.y;
}

function bottom(o: Obstacle): number {
  return o.center.y - o.halfExtents.y;
}

/** Squared XZ distance from (x, z) to the box footprint. */
function dist2(o: Obstacle, x: number, z: number): [number, number, number] {
  const cx = Math.min(Math.max(x, o.center.x - o.halfExtents.x), o.center.x + o.halfExtents.x);
  const cz = Math.min(Math.max(z, o.center.z - o.halfExtents.z), o.center.z + o.halfExtents.z);
  const dx = x - cx;
  const dz = z - cz;
  return [dx * dx + dz * dz, cx, cz];
}

interface PolyHit {
  inside: boolean;
  /** Distance to the boundary. */
  d: number;
  /** Closest boundary point. */
  qx: number;
  qz: number;
}

/** Containment and closest boundary point of (x, z) for a footprint polygon. */
export function polygonQuery(poly: CollisionPrism["footprint"], x: number, z: number): PolyHit {
  let inside = false;
  let best = Infinity;
  let qx = x;
  let qz = z;
  const n = poly.length;
  for (let i = 0, j = n - 1; i < n; j = i++) {
    const [ax, az] = poly[i]!;
    const [bx, bz] = poly[j]!;
    if (az > z !== bz > z && x < ((bx - ax) * (z - az)) / (bz - az) + ax) inside = !inside;
    const dx = bx - ax;
    const dz = bz - az;
    const len2 = dx * dx + dz * dz;
    const t = len2 > 1e-12 ? Math.min(Math.max(((x - ax) * dx + (z - az) * dz) / len2, 0), 1) : 0;
    const cx = ax + dx * t;
    const cz = az + dz * t;
    const d2 = (x - cx) * (x - cx) + (z - cz) * (z - cz);
    if (d2 < best) {
      best = d2;
      qx = cx;
      qz = cz;
    }
  }
  return { inside, d: Math.sqrt(best), qx, qz };
}

function nearBox(p: CollisionPrism, x: number, z: number, r: number): boolean {
  return x > p.minX - r && x < p.maxX + r && z > p.minZ - r && z < p.maxZ + r;
}

/** Highest walkable surface under a cylinder of `radius` at (x, z) that is not above `maxTop`. */
export function floorHeight(world: CollisionWorld, x: number, z: number, radius: number, maxTop: number): number {
  let floor = 0;
  for (const o of world.obstacles) {
    const t = top(o);
    if (t > maxTop || t <= floor) continue;
    if (dist2(o, x, z)[0] < radius * radius) floor = t;
  }
  for (const p of world.prisms ?? []) {
    if (p.top > maxTop || p.top <= floor || !nearBox(p, x, z, radius)) continue;
    const h = polygonQuery(p.footprint, x, z);
    if (h.inside || h.d < radius) floor = p.top;
  }
  return floor;
}

function pushOutPrism(pos: { x: number; z: number }, prism: CollisionPrism, radius: number): void {
  if (!nearBox(prism, pos.x, pos.z, radius)) return;
  const h = polygonQuery(prism.footprint, pos.x, pos.z);
  if (!h.inside && h.d >= radius) return;
  if (h.d < 1e-9) return; // exactly on the boundary: no direction to push
  const ux = (pos.x - h.qx) / h.d;
  const uz = (pos.z - h.qz) / h.d;
  // Outside: move away from the boundary. Inside: cross it and clear by the radius.
  const sign = h.inside ? -1 : 1;
  pos.x = h.qx + ux * radius * sign;
  pos.z = h.qz + uz * radius * sign;
}

function pushOut(p: { x: number; z: number }, o: Obstacle, radius: number): void {
  const [d2, cx, cz] = dist2(o, p.x, p.z);
  if (d2 >= radius * radius) return;
  if (d2 > 1e-12) {
    const d = Math.sqrt(d2);
    p.x = cx + ((p.x - cx) / d) * radius;
    p.z = cz + ((p.z - cz) / d) * radius;
    return;
  }
  const minX = o.center.x - o.halfExtents.x;
  const maxX = o.center.x + o.halfExtents.x;
  const minZ = o.center.z - o.halfExtents.z;
  const maxZ = o.center.z + o.halfExtents.z;
  const pen = [p.x - minX, maxX - p.x, p.z - minZ, maxZ - p.z];
  const i = pen.indexOf(Math.min(...pen));
  if (i === 0) p.x = minX - radius;
  else if (i === 1) p.x = maxX + radius;
  else if (i === 2) p.z = minZ - radius;
  else p.z = maxZ + radius;
}

export function stepMovement(
  state: KinState,
  input: MoveInput,
  cfg: MovementConfig,
  world: CollisionWorld,
  dt: number,
): KinState {
  const [tx, tz] = horizontalVelocity(cfg, input);
  const hasInput = Math.hypot(input.moveX, input.moveZ) > INPUT_DEADZONE;
  const accel = state.grounded
    ? hasInput
      ? cfg.groundAcceleration
      : cfg.groundDeceleration
    : cfg.airAcceleration;
  const [vx, vz] = approach(state.vx, state.vz, tx, tz, accel * dt);

  let vy = state.vy;
  if (state.grounded && input.jump) vy = cfg.jumpSpeed;
  vy = Math.max(vy - cfg.gravity * dt, -cfg.maxFallSpeed);

  const canStep = state.grounded && vy <= 0;
  // Boxes whose top is at most this high are floors; taller ones are walls.
  const walkableTop = state.y + (canStep ? cfg.stepHeight + 0.01 : 0.01);
  const radius = cfg.capsuleRadius + cfg.controllerOffset;
  const height = 2 * (cfg.capsuleRadius + cfg.capsuleHalfHeight);

  let y = state.y + vy * dt;
  const p = { x: state.x + vx * dt, z: state.z + vz * dt };
  for (const o of world.obstacles) {
    if (top(o) <= walkableTop) continue;
    if (Math.min(y, state.y) >= top(o) || Math.max(y, state.y) + height <= bottom(o)) continue;
    pushOut(p, o, radius);
  }
  for (const prism of world.prisms ?? []) {
    if (prism.top <= walkableTop) continue;
    if (Math.min(y, state.y) >= prism.top || Math.max(y, state.y) + height <= prism.base) continue;
    pushOutPrism(p, prism, radius);
  }
  // Other players: same-size cylinders; the server keeps them 2r + skin apart.
  const apart = 2 * cfg.capsuleRadius + cfg.controllerOffset;
  for (const o of world.players ?? []) {
    if (Math.abs(o.y - y) >= height) continue;
    const dx = p.x - o.x;
    const dz = p.z - o.z;
    const d = Math.hypot(dx, dz);
    if (d >= apart) continue;
    if (d < 1e-6) {
      // Exactly coincident: push back along the direction we came from.
      const bx = state.x - o.x;
      const bz = state.z - o.z;
      const bl = Math.hypot(bx, bz) || 1;
      p.x = o.x + (bx / bl) * apart;
      p.z = o.z + (bz / bl) * apart;
    } else {
      p.x = o.x + (dx / d) * apart;
      p.z = o.z + (dz / d) * apart;
    }
  }
  // Vehicles: capsules lying along their facing, up to roof height.
  for (const v of world.vehicles ?? []) {
    if (y > 2 * v.radius + 0.1) continue; // standing on the roof
    const fx = -Math.sin(v.yaw);
    const fz = -Math.cos(v.yaw);
    const t = Math.min(Math.max((p.x - v.x) * fx + (p.z - v.z) * fz, -v.half), v.half);
    const qx = v.x + fx * t;
    const qz = v.z + fz * t;
    const d = Math.hypot(p.x - qx, p.z - qz);
    const need = radius + v.radius;
    if (d >= need) continue;
    const ux = d > 1e-9 ? (p.x - qx) / d : 1;
    const uz = d > 1e-9 ? (p.z - qz) / d : 0;
    p.x = qx + ux * need;
    p.z = qz + uz * need;
  }
  const limit = world.groundHalfExtent - cfg.capsuleRadius;
  p.x = Math.min(Math.max(p.x, -limit), limit);
  p.z = Math.min(Math.max(p.z, -limit), limit);

  const floor = floorHeight(world, p.x, p.z, radius, walkableTop);
  let grounded = false;
  if (y <= floor) {
    y = floor;
    grounded = true;
  } else if (canStep && y - floor <= cfg.stepHeight + SNAP_EXTRA) {
    y = floor;
    grounded = true;
  }
  if (grounded && vy < 0) vy = 0;

  const facing = hasInput ? turnTowards(state.facing, facingOf(tx, tz), cfg.turnSpeed * dt) : state.facing;
  return {
    x: p.x,
    y,
    z: p.z,
    vx: (p.x - state.x) / dt,
    vy,
    vz: (p.z - state.z) / dt,
    facing,
    grounded,
  };
}

/** Rebuild predicted state from an authoritative entity state. */
export function fromServer(
  p: { x: number; y: number; z: number },
  v: { x: number; y: number; z: number },
  facing: number,
  cfg: MovementConfig,
  world: CollisionWorld,
): KinState {
  const radius = cfg.capsuleRadius + cfg.controllerOffset;
  const floor = floorHeight(world, p.x, p.z, radius, p.y + GROUND_EPS);
  return {
    x: p.x,
    y: p.y,
    z: p.z,
    vx: v.x,
    vy: v.y,
    vz: v.z,
    facing,
    grounded: p.y - floor <= GROUND_EPS && v.y <= 0,
  };
}
