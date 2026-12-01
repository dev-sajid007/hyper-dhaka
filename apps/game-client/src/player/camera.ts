// Third-person orbit camera with collision. The boom (pivot → camera) is
// shortened instantly when geometry blocks it and eased back out afterwards,
// so the view never clips into walls but also does not pop on release.
import { Ray, Vector3, type AbstractMesh, type Scene, type UniversalCamera } from "@babylonjs/core";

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
