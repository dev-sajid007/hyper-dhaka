// Procedural locomotion animator. Pure logic: turns movement signals into
// joint angles for the humanoid rig. Used for the local player (from
// prediction) and remote players (from interpolated snapshots).
//
// Joint angles are rotations about the joint's local X axis unless noted.
// The character faces −Z; a positive leg/arm angle swings the limb forward.

export type AnimState = "idle" | "walk" | "run" | "jump" | "fall" | "land";

export interface AnimSignals {
  /** Horizontal speed (m/s). */
  speed: number;
  /** Vertical velocity (m/s). */
  vy: number;
  grounded: boolean;
  /** Facing change rate (rad/s, positive = turning left). */
  turnRate: number;
  /** Rate of change of horizontal speed (m/s²). */
  accel: number;
}

export interface LimbPose {
  /** Hip or shoulder swing. */
  upper: number;
  /** Knee or elbow bend (always ≥ 0, bends the natural way). */
  lower: number;
}

export interface Pose {
  /** Vertical offset of the pelvis from its rest height (m). */
  hipOffset: number;
  /** Forward lean of the whole body (rad, positive leans forward). */
  lean: number;
  /** Sideways lean into turns (rad, about the forward axis). */
  bank: number;
  /** Extra torso twist counter to the legs (rad, about Y). */
  twist: number;
  headPitch: number;
  legL: LimbPose;
  legR: LimbPose;
  armL: LimbPose;
  armR: LimbPose;
  /** Arms raised sideways (rad), used in the air. */
  armSpread: number;
}

export const WALK_SPEED_REF = 4;
export const RUN_SPEED_REF = 7;

/** Metres covered per full gait cycle (two steps) at walk and run. */
const STRIDE_WALK = 1.5;
const STRIDE_RUN = 2.4;
const LAND_TIME = 0.22;
const AIR_BLEND_RATE = 12;
const LOCO_BLEND_RATE = 8;

const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), hi);
const lerp = (a: number, b: number, t: number) => a + (b - a) * t;
const approach = (v: number, target: number, rate: number, dt: number) => lerp(v, target, 1 - Math.exp(-rate * dt));

export function restPose(): Pose {
  const limb = () => ({ upper: 0, lower: 0 });
  return {
    hipOffset: 0,
    lean: 0,
    bank: 0,
    twist: 0,
    headPitch: 0,
    legL: limb(),
    legR: limb(),
    armL: limb(),
    armR: limb(),
    armSpread: 0.08,
  };
}

export class Animator {
  /** Gait phase in radians; advances with distance travelled. */
  phase = 0;
  state: AnimState = "idle";
  private time = 0;
  private moveWeight = 0;
  private runWeight = 0;
  private airWeight = 0;
  private landTimer = 0;
  private landStrength = 0;
  private lastVy = 0;
  private wasGrounded = true;
  private lean = 0;
  private bank = 0;

  update(sig: AnimSignals, dt: number): Pose {
    this.time += dt;
    const speed = Math.max(0, sig.speed);

    // Landing impulse on air → ground transitions.
    if (sig.grounded && !this.wasGrounded) {
      this.landStrength = clamp(-this.lastVy / 8, 0.25, 1);
      this.landTimer = LAND_TIME;
    }
    this.wasGrounded = sig.grounded;
    this.lastVy = sig.vy;
    this.landTimer = Math.max(0, this.landTimer - dt);

    const moving = clamp(speed / 1.2, 0, 1);
    const running = clamp((speed - WALK_SPEED_REF) / (RUN_SPEED_REF - WALK_SPEED_REF), 0, 1);
    this.moveWeight = approach(this.moveWeight, moving, LOCO_BLEND_RATE, dt);
    this.runWeight = approach(this.runWeight, running, LOCO_BLEND_RATE, dt);
    this.airWeight = approach(this.airWeight, sig.grounded ? 0 : 1, AIR_BLEND_RATE, dt);

    // Distance-driven phase keeps feet planted at any speed.
    const stride = lerp(STRIDE_WALK, STRIDE_RUN, this.runWeight);
    if (sig.grounded) this.phase = (this.phase + (speed * dt * 2 * Math.PI) / stride) % (2 * Math.PI);

    this.state = !sig.grounded
      ? sig.vy > 0
        ? "jump"
        : "fall"
      : this.landTimer > 0
        ? "land"
        : speed < 0.3
          ? "idle"
          : running > 0.5
            ? "run"
            : "walk";

    const pose = restPose();
    const m = this.moveWeight;
    const r = this.runWeight;
    const s = Math.sin(this.phase);
    const c = Math.cos(this.phase);

    // Locomotion.
    const legAmp = lerp(0.5, 0.85, r) * m;
    const kneeAmp = lerp(0.6, 1.3, r) * m;
    const armAmp = lerp(0.35, 0.7, r) * m;
    pose.legL.upper = legAmp * s;
    pose.legR.upper = -legAmp * s;
    // Knee folds while the leg swings forward (recovery phase).
    pose.legL.lower = 0.05 + kneeAmp * Math.max(0, c);
    pose.legR.lower = 0.05 + kneeAmp * Math.max(0, -c);
    pose.armL.upper = -armAmp * s;
    pose.armR.upper = armAmp * s;
    const elbow = lerp(0.25, 0.35, m) + lerp(0, 1.1, r) * m;
    pose.armL.lower = elbow;
    pose.armR.lower = elbow;
    pose.hipOffset = -lerp(0.025, 0.06, r) * m * Math.abs(c);
    pose.twist = 0.12 * m * s;

    // Idle breathing.
    const idle = 1 - m;
    pose.lean += 0.015 * idle * Math.sin(this.time * 1.8);
    pose.armSpread += 0.04 * idle * Math.sin(this.time * 1.8);

    // Lean into speed and acceleration, bank into turns.
    const targetLean = clamp(0.03 * speed + 0.015 * sig.accel, -0.25, 0.35);
    // Turning left (positive turn rate) banks left.
    const targetBank = clamp(0.035 * sig.turnRate * speed, -0.3, 0.3);
    this.lean = approach(this.lean, targetLean, 8, dt);
    this.bank = approach(this.bank, targetBank, 8, dt);
    pose.lean += this.lean * (1 - this.airWeight);
    pose.bank = this.bank * (1 - this.airWeight);
    pose.headPitch = -0.6 * pose.lean;

    // Airborne: tuck while rising, reach down while falling.
    const a = this.airWeight;
    if (a > 1e-3) {
      const rising = clamp(sig.vy / 6, -1, 1);
      const airLegL: LimbPose = { upper: lerp(0.2, 0.9, Math.max(0, rising)), lower: lerp(0.3, 1.2, Math.max(0, rising)) };
      const airLegR: LimbPose = { upper: lerp(-0.1, -0.25, Math.max(0, rising)), lower: lerp(0.15, 0.5, Math.max(0, rising)) };
      blendLimb(pose.legL, airLegL, a);
      blendLimb(pose.legR, airLegR, a);
      blendLimb(pose.armL, { upper: 0.4, lower: 0.4 }, a);
      blendLimb(pose.armR, { upper: -0.3, lower: 0.4 }, a);
      pose.armSpread = lerp(pose.armSpread, lerp(0.5, 0.9, Math.max(0, -rising)), a);
      pose.hipOffset = lerp(pose.hipOffset, 0, a);
      pose.twist *= 1 - a;
    }

    // Landing squash: dip the hips and bend the knees, then recover.
    if (this.landTimer > 0) {
      const t = 1 - this.landTimer / LAND_TIME;
      const k = Math.sin(Math.PI * t) * this.landStrength;
      pose.hipOffset -= 0.16 * k;
      pose.legL.lower += 0.9 * k;
      pose.legR.lower += 0.9 * k;
      pose.legL.upper += 0.45 * k;
      pose.legR.upper += 0.45 * k;
      pose.lean += 0.25 * k;
    }
    return pose;
  }
}

function blendLimb(into: LimbPose, target: LimbPose, w: number): void {
  into.upper = lerp(into.upper, target.upper, w);
  into.lower = lerp(into.lower, target.lower, w);
}

/** Estimates animation signals from successive positions/facings (remote players). */
export class MotionTracker {
  private last: { x: number; y: number; z: number; facing: number } | null = null;
  private speed = 0;
  private vy = 0;
  private turnRate = 0;
  private accel = 0;

  update(p: { x: number; y: number; z: number }, facing: number, dt: number): Omit<AnimSignals, "grounded"> {
    if (this.last && dt > 1e-4) {
      const hs = Math.hypot(p.x - this.last.x, p.z - this.last.z) / dt;
      const vy = (p.y - this.last.y) / dt;
      let df = facing - this.last.facing;
      df = Math.atan2(Math.sin(df), Math.cos(df));
      const prevSpeed = this.speed;
      // Smooth: interpolated motion is piecewise linear between snapshots.
      this.speed = approach(this.speed, hs, 20, dt);
      this.vy = approach(this.vy, vy, 20, dt);
      this.turnRate = approach(this.turnRate, df / dt, 10, dt);
      this.accel = approach(this.accel, (this.speed - prevSpeed) / dt, 6, dt);
    }
    this.last = { x: p.x, y: p.y, z: p.z, facing };
    return { speed: this.speed, vy: this.vy, turnRate: this.turnRate, accel: this.accel };
  }
}
