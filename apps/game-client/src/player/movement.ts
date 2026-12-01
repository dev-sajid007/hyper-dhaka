// Client-side mirror of crates/game-player `step_player`, used for local
// prediction. The server uses Rapier's character controller; here static
// boxes are resolved with a cylinder-vs-AABB push-out on XZ. Small
// differences are corrected by reconciliation.
import type { Input, MovementConfig, WorldConfig } from "@hyper-dhaka/game-types";

export interface KinState {
  x: number;
  y: number;
  z: number;
  vx: number;
  vy: number;
  vz: number;
  yaw: number;
  grounded: boolean;
}

export type MoveInput = Pick<Input, "moveX" | "moveZ" | "yaw" | "jump" | "sprint">;

const GROUND_EPS = 0.05;

export function wrapAngle(a: number): number {
  const tau = Math.PI * 2;
  let r = ((a % tau) + tau) % tau;
  if (r > Math.PI) r -= tau;
  return r;
}

/** Yaw 0 faces −Z; +X is right (right-handed, Y-up). */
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

function resolveObstacles(next: KinState, world: WorldConfig, radius: number, height: number): void {
  for (const o of world.obstacles) {
    const bottom = o.center.y - o.halfExtents.y;
    const top = o.center.y + o.halfExtents.y;
    if (next.y >= top || next.y + height <= bottom) continue;
    const minX = o.center.x - o.halfExtents.x;
    const maxX = o.center.x + o.halfExtents.x;
    const minZ = o.center.z - o.halfExtents.z;
    const maxZ = o.center.z + o.halfExtents.z;
    const cx = Math.min(Math.max(next.x, minX), maxX);
    const cz = Math.min(Math.max(next.z, minZ), maxZ);
    const dx = next.x - cx;
    const dz = next.z - cz;
    const d2 = dx * dx + dz * dz;
    if (d2 >= radius * radius) continue;
    if (d2 > 1e-12) {
      const d = Math.sqrt(d2);
      next.x = cx + (dx / d) * radius;
      next.z = cz + (dz / d) * radius;
    } else {
      // Centre inside the box: push out along the shallowest axis.
      const pen = [next.x - minX, maxX - next.x, next.z - minZ, maxZ - next.z];
      const i = pen.indexOf(Math.min(...pen));
      if (i === 0) next.x = minX - radius;
      else if (i === 1) next.x = maxX + radius;
      else if (i === 2) next.z = minZ - radius;
      else next.z = maxZ + radius;
    }
  }
}

export function stepMovement(
  state: KinState,
  input: MoveInput,
  cfg: MovementConfig,
  world: WorldConfig,
  dt: number,
): KinState {
  const [vx, vz] = horizontalVelocity(cfg, input);
  let vy = state.vy;
  if (state.grounded && input.jump) vy = cfg.jumpSpeed;
  vy = Math.max(vy - cfg.gravity * dt, -cfg.maxFallSpeed);

  const next: KinState = {
    x: state.x + vx * dt,
    y: state.y + vy * dt,
    z: state.z + vz * dt,
    vx,
    vy,
    vz,
    yaw: wrapAngle(input.yaw),
    grounded: false,
  };
  if (next.y <= 0) {
    next.y = 0;
    next.grounded = true;
    if (next.vy < 0) next.vy = 0;
  }
  const radius = cfg.capsuleRadius + cfg.controllerOffset;
  resolveObstacles(next, world, radius, 2 * (cfg.capsuleRadius + cfg.capsuleHalfHeight));
  const limit = world.groundHalfExtent - cfg.capsuleRadius;
  next.x = Math.min(Math.max(next.x, -limit), limit);
  next.z = Math.min(Math.max(next.z, -limit), limit);
  next.vx = (next.x - state.x) / dt;
  next.vz = (next.z - state.z) / dt;
  return next;
}

/** Rebuild predicted state from an authoritative entity state. */
export function fromServer(
  p: { x: number; y: number; z: number },
  v: { x: number; y: number; z: number },
  yaw: number,
): KinState {
  return { x: p.x, y: p.y, z: p.z, vx: v.x, vy: v.y, vz: v.z, yaw, grounded: p.y <= GROUND_EPS && v.y <= 0 };
}
