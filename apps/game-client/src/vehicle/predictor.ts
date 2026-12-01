// Local vehicle prediction while driving: same pattern as the on-foot
// Predictor (apply inputs locally, rewind to the server state on each
// snapshot, replay unacknowledged inputs, smooth the visual correction).
import type { EntityState, Input, VehicleSpec } from "@hyper-dhaka/game-types";
import { wrapAngle, type CollisionWorld } from "../player/movement";
import { controlsOf, stepVehicle, vehicleStateOf, type VehicleState } from "./drive";

const SNAP_DISTANCE = 4;
const SMOOTHING = 10;

export class VehiclePredictor {
  state: VehicleState;
  private prev: VehicleState;
  private pending: Input[] = [];
  private offset = { x: 0, z: 0, yaw: 0 };
  lastCorrection = 0;

  constructor(
    readonly vehicleId: number,
    readonly spec: VehicleSpec,
    initial: VehicleState,
    private readonly world: CollisionWorld,
    private readonly dt: number,
  ) {
    this.state = initial;
    this.prev = initial;
  }

  applyLocal(input: Input): void {
    this.prev = this.state;
    this.state = stepVehicle(this.spec, this.state, controlsOf(input), this.world, this.dt, this.vehicleId);
    this.pending.push(input);
    if (this.pending.length > 120) this.pending.shift();
  }

  reconcile(server: EntityState, ackSeq: number): void {
    this.pending = this.pending.filter((i) => i.seq > ackSeq);
    let s = vehicleStateOf(server);
    let prev = s;
    for (const input of this.pending) {
      prev = s;
      s = stepVehicle(this.spec, s, controlsOf(input), this.world, this.dt, this.vehicleId);
    }
    const dx = this.state.x - s.x;
    const dz = this.state.z - s.z;
    const dyaw = wrapAngle(this.state.yaw - s.yaw);
    this.lastCorrection = Math.hypot(dx, dz);
    if (this.lastCorrection > SNAP_DISTANCE) this.offset = { x: 0, z: 0, yaw: 0 };
    else {
      this.offset.x += dx;
      this.offset.z += dz;
      this.offset.yaw += dyaw;
    }
    this.state = s;
    this.prev = this.pending.length > 0 ? prev : s;
  }

  renderPose(alpha: number, frameDt: number): VehicleState {
    const k = Math.exp(-SMOOTHING * frameDt);
    this.offset.x *= k;
    this.offset.z *= k;
    this.offset.yaw *= k;
    const a = Math.min(Math.max(alpha, 0), 1);
    return {
      x: this.prev.x + (this.state.x - this.prev.x) * a + this.offset.x,
      z: this.prev.z + (this.state.z - this.prev.z) * a + this.offset.z,
      yaw: wrapAngle(this.prev.yaw + wrapAngle(this.state.yaw - this.prev.yaw) * a + this.offset.yaw),
      speed: this.state.speed,
      steer: this.prev.steer + (this.state.steer - this.prev.steer) * a,
    };
  }
}
