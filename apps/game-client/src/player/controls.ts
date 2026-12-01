// Keyboard + pointer-lock mouse input. Produces one sample per fixed step.
import { wrapAngle, type MoveInput } from "./movement";

const MOUSE_SENSITIVITY = 0.0025;
const MIN_PITCH = -0.2;
const MAX_PITCH = 1.2;

export class Controls {
  yaw = 0;
  /** Camera pitch (radians above horizontal). */
  pitch = 0.35;
  private keys = new Set<string>();
  private zoomDelta = 0;
  /** `performance.now()` of the last mouse-look movement. */
  lastLookAt = 0;
  private disposers: Array<() => void> = [];

  constructor(private readonly canvas: HTMLCanvasElement) {
    const down = (e: KeyboardEvent) => {
      this.keys.add(e.code);
      if (e.code === "Space") e.preventDefault();
    };
    const up = (e: KeyboardEvent) => this.keys.delete(e.code);
    const blur = () => this.keys.clear();
    const click = () => {
      if (document.pointerLockElement !== canvas) void canvas.requestPointerLock?.();
    };
    const move = (e: MouseEvent) => {
      if (document.pointerLockElement !== canvas) return;
      this.yaw = wrapAngle(this.yaw - e.movementX * MOUSE_SENSITIVITY);
      if (e.movementX !== 0 || e.movementY !== 0) this.lastLookAt = performance.now();
      this.pitch = Math.min(MAX_PITCH, Math.max(MIN_PITCH, this.pitch + e.movementY * MOUSE_SENSITIVITY));
    };
    const wheel = (e: WheelEvent) => {
      e.preventDefault();
      this.zoomDelta += Math.sign(e.deltaY) * 0.12;
    };
    window.addEventListener("keydown", down);
    canvas.addEventListener("wheel", wheel, { passive: false });
    window.addEventListener("keyup", up);
    window.addEventListener("blur", blur);
    canvas.addEventListener("click", click);
    document.addEventListener("mousemove", move);
    this.disposers.push(
      () => window.removeEventListener("keydown", down),
      () => canvas.removeEventListener("wheel", wheel),
      () => window.removeEventListener("keyup", up),
      () => window.removeEventListener("blur", blur),
      () => canvas.removeEventListener("click", click),
      () => document.removeEventListener("mousemove", move),
    );
  }

  /** Accumulated wheel zoom since the last call (log-scale units). */
  consumeZoom(): number {
    const z = this.zoomDelta;
    this.zoomDelta = 0;
    return z;
  }

  get pointerLocked(): boolean {
    return document.pointerLockElement === this.canvas;
  }

  private axis(neg: string[], pos: string[]): number {
    const n = neg.some((k) => this.keys.has(k)) ? 1 : 0;
    const p = pos.some((k) => this.keys.has(k)) ? 1 : 0;
    return p - n;
  }

  sample(): MoveInput & { interact: boolean; talk: boolean } {
    return {
      moveX: this.axis(["KeyA", "ArrowLeft"], ["KeyD", "ArrowRight"]),
      moveZ: this.axis(["KeyS", "ArrowDown"], ["KeyW", "ArrowUp"]),
      yaw: this.yaw,
      jump: this.keys.has("Space"),
      sprint: this.keys.has("ShiftLeft") || this.keys.has("ShiftRight"),
      interact: this.keys.has("KeyE"),
      talk: this.keys.has("KeyF"),
    };
  }

  dispose(): void {
    for (const d of this.disposers) d();
  }
}
