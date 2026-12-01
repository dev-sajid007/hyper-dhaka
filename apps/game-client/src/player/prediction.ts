// Local-player prediction and reconciliation.
//
// Each fixed client step produces one input (sent to the server) and applies
// it locally. When a snapshot acknowledges `ackSeq`, we rewind to the
// authoritative state, replay the still-unacknowledged inputs, and fold the
// resulting jump into a decaying visual offset so corrections are smooth.
import type { EntityState, Input, MovementConfig } from "@hyper-dhaka/game-types";
import { fromServer, stepMovement, wrapAngle, yawOfQuat, type CollisionWorld, type KinState } from "./movement";

/** Corrections larger than this snap instead of smoothing (metres). */
const SNAP_DISTANCE = 3;
/** Visual error decay rate (1/s). */
const SMOOTHING = 12;
/** Unacknowledged inputs kept before the oldest are discarded. */
const MAX_PENDING = 120;

export interface Vec3Like {
  x: number;
  y: number;
  z: number;
}

export class Predictor {
  state: KinState;
  private prev: KinState;
  private pending: Input[] = [];
  private offset: Vec3Like = { x: 0, y: 0, z: 0 };
  lastCorrection = 0;

  constructor(
    initial: KinState,
    private readonly cfg: MovementConfig,
    private readonly world: CollisionWorld,
    private readonly dt: number,
  ) {
    this.state = initial;
    this.prev = initial;
  }

  get pendingCount(): number {
    return this.pending.length;
  }

  /** Apply one fixed-step input locally and remember it for replay. */
  applyLocal(input: Input): void {
    this.prev = this.state;
    this.state = stepMovement(this.state, input, this.cfg, this.world, this.dt);
    this.pending.push(input);
    if (this.pending.length > MAX_PENDING) this.pending.shift();
  }

  reconcile(server: EntityState, ackSeq: number): void {
    this.pending = this.pending.filter((i) => i.seq > ackSeq);
    let s = fromServer(server.position, server.velocity, yawOfQuat(server.rotation), this.cfg, this.world);
    let prev = s;
    for (const input of this.pending) {
      prev = s;
      s = stepMovement(s, input, this.cfg, this.world, this.dt);
    }
    const dx = this.state.x - s.x;
    const dy = this.state.y - s.y;
    const dz = this.state.z - s.z;
    const err = Math.hypot(dx, dy, dz);
    this.lastCorrection = err;
    if (err > SNAP_DISTANCE) {
      this.offset = { x: 0, y: 0, z: 0 };
    } else {
      this.offset.x += dx;
      this.offset.y += dy;
      this.offset.z += dz;
    }
    this.state = s;
    this.prev = this.pending.length > 0 ? prev : s;
  }

  /** Rendered position: interpolated between fixed steps plus smoothed error. */
  renderPosition(alpha: number, frameDt: number): Vec3Like {
    const k = Math.exp(-SMOOTHING * frameDt);
    this.offset.x *= k;
    this.offset.y *= k;
    this.offset.z *= k;
    const a = Math.min(Math.max(alpha, 0), 1);
    return {
      x: this.prev.x + (this.state.x - this.prev.x) * a + this.offset.x,
      y: this.prev.y + (this.state.y - this.prev.y) * a + this.offset.y,
      z: this.prev.z + (this.state.z - this.prev.z) * a + this.offset.z,
    };
  }

  /** Facing interpolated between fixed steps along the short arc. */
  renderFacing(alpha: number): number {
    const a = Math.min(Math.max(alpha, 0), 1);
    return wrapAngle(this.prev.facing + wrapAngle(this.state.facing - this.prev.facing) * a);
  }

  /** Velocity of the latest predicted step. */
  get velocity(): Vec3Like {
    return { x: this.state.vx, y: this.state.vy, z: this.state.vz };
  }

  /** Distance between predicted state and the given authoritative position. */
  divergenceFrom(p: Vec3Like): number {
    return Math.hypot(this.state.x - p.x, this.state.y - p.y, this.state.z - p.z);
  }
}
