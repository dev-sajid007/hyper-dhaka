// Procedural vehicle meshes: a compact car, a CNG auto-rickshaw and a city
// bus. Local space: ground at y = 0, facing −Z, +X to the right. Wheels spin
// with speed, the front wheel(s) steer, brake lights and indicators light up.
import {
  Color3,
  MeshBuilder,
  PBRMaterial,
  Quaternion,
  TransformNode,
  type AbstractMesh,
  type Mesh,
  type Scene,
} from "@babylonjs/core";
import type { VehicleModel, VehicleSpec } from "@hyper-dhaka/game-types";

export interface CasterSink {
  addCaster(mesh: AbstractMesh): void;
}

const CAR_COLOURS: [number, number, number][] = [
  [0.86, 0.86, 0.88], // white
  [0.55, 0.56, 0.6], // silver
  [0.12, 0.13, 0.15], // black
  [0.62, 0.1, 0.1], // red
  [0.13, 0.25, 0.48], // blue
];
const CNG_GREEN: [number, number, number] = [0.1, 0.48, 0.25];
/// Bus liveries: lower body colour (the upper body is cream).
const BUS_LIVERIES: [number, number, number][] = [
  [0.62, 0.12, 0.1], // red
  [0.12, 0.33, 0.55], // blue
  [0.14, 0.42, 0.24], // green
];
const INDICATOR_PERIOD_MS = 700;

interface Wheel {
  spin: TransformNode;
  steer: TransformNode | null;
  radius: number;
}

export class VehicleMesh {
  readonly root: TransformNode;
  private readonly wheels: Wheel[] = [];
  private readonly meshes: Mesh[] = [];
  private spinAngle = 0;
  private readonly tailMat: PBRMaterial;
  private readonly blinkL: PBRMaterial;
  private readonly blinkR: PBRMaterial;
  private lightState = "";

  constructor(
    scene: Scene,
    shadows: CasterSink,
    readonly id: number,
    readonly spec: VehicleSpec,
    /** Paint of an owned vehicle (palette index); default varies by id. */
    colour?: number | null,
  ) {
    this.root = new TransformNode(`vehicle-${id}`, scene);
    this.root.rotationQuaternion = Quaternion.Identity();
    const pbr = (name: string, c: [number, number, number], roughness: number, metallic = 0) => {
      const m = new PBRMaterial(`vehicle-${id}-${name}`, scene);
      m.albedoColor = Color3.FromArray(c);
      m.roughness = roughness;
      m.metallic = metallic;
      return m;
    };
    const box = (name: string, w: number, h: number, d: number, x: number, y: number, z: number, mat: PBRMaterial, parent = this.root) => {
      const m = MeshBuilder.CreateBox(`vehicle-${id}-${name}`, { width: w, height: h, depth: d }, scene);
      m.position.set(x, y, z);
      m.parent = parent;
      m.material = mat;
      this.meshes.push(m);
      return m;
    };
    const glass = pbr("glass", [0.08, 0.1, 0.12], 0.08, 0.1);
    const tyre = pbr("tyre", [0.04, 0.04, 0.045], 0.8);
    const rim = pbr("rim", [0.7, 0.7, 0.72], 0.35, 0.8);
    const lamp = pbr("lamp", [0.95, 0.92, 0.8], 0.2);
    const tail = pbr("tail", [0.7, 0.05, 0.04], 0.3);
    this.tailMat = tail;
    const dark = pbr("trim", [0.08, 0.08, 0.09], 0.6);
    this.blinkL = pbr("blink-l", [0.85, 0.45, 0.05], 0.3);
    this.blinkR = pbr("blink-r", [0.85, 0.45, 0.05], 0.3);
    /** Amber indicator lamps at the four corners. */
    const indicators = (halfW: number, y: number, front: number, back: number) => {
      for (const s of [-1, 1]) {
        const mat = s < 0 ? this.blinkL : this.blinkR;
        box(`ind-f${s}`, 0.1, 0.08, 0.05, s * (halfW - 0.06), y, front, mat);
        box(`ind-r${s}`, 0.1, 0.08, 0.05, s * (halfW - 0.06), y, back, mat);
      }
    };

    const wheel = (x: number, z: number, r: number, width: number, steers: boolean) => {
      const steerNode = new TransformNode(`vehicle-${id}-steer`, scene);
      steerNode.parent = this.root;
      steerNode.position.set(x, r, z);
      const spin = new TransformNode(`vehicle-${id}-spin`, scene);
      spin.parent = steerNode;
      const t = MeshBuilder.CreateCylinder(`vehicle-${id}-tyre`, { diameter: 2 * r, height: width, tessellation: 18 }, scene);
      t.rotation.z = Math.PI / 2;
      t.parent = spin;
      t.material = tyre;
      const hub = MeshBuilder.CreateCylinder(`vehicle-${id}-hub`, { diameter: r * 1.1, height: width + 0.02, tessellation: 10 }, scene);
      hub.rotation.z = Math.PI / 2;
      hub.parent = spin;
      hub.material = rim;
      this.meshes.push(t, hub);
      this.wheels.push({ spin, steer: steers ? steerNode : null, radius: r });
    };

    const L = spec.length;
    const W = spec.width;
    if (spec.model === "car") {
      const paint = pbr("paint", CAR_COLOURS[(colour ?? id) % CAR_COLOURS.length]!, 0.3, 0.4);
      const r = 0.31;
      box("body", W, 0.62, L, 0, 0.3 + 0.31, 0, paint);
      box("hood", W * 0.98, 0.12, L * 0.28, 0, 0.98, -L * 0.33, paint);
      // Glasshouse: glass shell with a painted roof.
      box("cabin", W * 0.86, 0.5, L * 0.5, 0, 1.17, L * 0.04, glass);
      box("roof", W * 0.84, 0.06, L * 0.42, 0, 1.45, L * 0.05, paint);
      box("bumper-f", W * 1.0, 0.18, 0.12, 0, 0.4, -L / 2 + 0.02, dark);
      box("bumper-r", W * 1.0, 0.18, 0.12, 0, 0.4, L / 2 - 0.02, dark);
      for (const s of [-1, 1]) {
        box(`head${s}`, 0.34, 0.12, 0.05, s * (W / 2 - 0.25), 0.74, -L / 2 + 0.01, lamp);
        box(`tail${s}`, 0.3, 0.12, 0.05, s * (W / 2 - 0.22), 0.76, L / 2 - 0.01, tail);
        box(`mirror${s}`, 0.12, 0.08, 0.14, s * (W / 2 + 0.05), 1.05, -L * 0.12, paint);
      }
      indicators(W / 2, 0.62, -L / 2 + 0.0, L / 2 - 0.0);
      const ax = W / 2 - 0.12;
      const az = spec.wheelbase / 2;
      for (const s of [-1, 1]) {
        wheel(s * ax, -az, r, 0.2, true);
        wheel(s * ax, az, r, 0.2, false);
      }
    } else if (spec.model === "bus") {
      const lower = pbr("paint", BUS_LIVERIES[(colour ?? id) % BUS_LIVERIES.length]!, 0.45, 0.15);
      const cream = pbr("cream", [0.9, 0.86, 0.74], 0.5, 0.05);
      const r = 0.48;
      const H = spec.height;
      // Lower body, window band, cream upper body and roof.
      box("lower", W, 1.05, L, 0, 0.38 + 0.525, 0, lower);
      box("windows", W * 0.995, 0.95, L * 0.96, 0, 1.43 + 0.475, L * 0.01, glass);
      box("upper", W, 0.5, L, 0, 2.38 + 0.25, 0, cream);
      box("roof", W * 0.92, 0.1, L * 0.94, 0, H - 0.05, 0, cream);
      // Window pillars along both sides.
      for (let k = 0; k < 7; k++) {
        const z = -L * 0.36 + (k * L * 0.76) / 6;
        for (const s of [-1, 1]) box(`post${k}${s}`, 0.04, 0.95, 0.14, s * (W / 2 + 0.002), 1.9, z, cream);
      }
      // Front: windscreen, destination board, bumper, lamps.
      box("screen", W * 0.9, 1.1, 0.04, 0, 1.85, -L / 2 - 0.005, glass);
      box("dest", W * 0.7, 0.24, 0.05, 0, 2.55, -L / 2 - 0.01, dark);
      box("bumper-f", W, 0.3, 0.14, 0, 0.55, -L / 2 + 0.03, dark);
      box("bumper-r", W, 0.3, 0.14, 0, 0.55, L / 2 - 0.03, dark);
      // Doors on the kerb (left, −X) side in left-hand traffic.
      for (const z of [-L * 0.4, L * 0.05]) box(`door${z}`, 0.04, 1.9, 0.95, -W / 2 - 0.01, 1.35, z, glass);
      for (const s of [-1, 1]) {
        box(`head${s}`, 0.3, 0.16, 0.05, s * (W / 2 - 0.3), 0.85, -L / 2 - 0.005, lamp);
        box(`tail${s}`, 0.18, 0.32, 0.05, s * (W / 2 - 0.16), 0.95, L / 2 + 0.005, tail);
        box(`mirror${s}`, 0.08, 0.35, 0.08, s * (W / 2 + 0.09), 2.0, -L / 2 + 0.25, dark);
      }
      indicators(W / 2, 1.2, -L / 2 - 0.01, L / 2 + 0.01);
      const ax = W / 2 - 0.2;
      for (const s of [-1, 1]) {
        wheel(s * ax, -spec.wheelbase / 2 - 0.4, r, 0.3, true);
        wheel(s * ax, spec.wheelbase / 2 - 0.4, r, 0.4, false);
      }
    } else {
      const body = pbr("paint", CNG_GREEN, 0.35, 0.2);
      const canopy = pbr("canopy", [0.06, 0.06, 0.06], 0.85);
      const grille = pbr("grille", [0.15, 0.15, 0.16], 0.5, 0.6);
      const r = 0.24;
      // Tapered nose, passenger tub, black canvas canopy, steel grille doors.
      box("tub", W, 0.55, L * 0.62, 0, 0.62, L * 0.12, body);
      box("nose", W * 0.55, 0.75, L * 0.32, 0, 0.72, -L * 0.32, body);
      box("dash", W * 0.9, 0.08, 0.5, 0, 1.0, -L * 0.18, body);
      box("canopy", W * 1.02, 0.08, L * 0.86, 0, 1.72, L * 0.02, canopy);
      box("canopy-back", W * 1.02, 0.78, 0.06, 0, 1.32, L * 0.44, canopy);
      box("screen", W * 0.9, 0.62, 0.04, 0, 1.36, -L * 0.3, glass);
      for (const s of [-1, 1]) {
        box(`pillar${s}`, 0.05, 0.75, 0.05, s * (W / 2 - 0.03), 1.33, -L * 0.3, canopy);
        box(`door${s}`, 0.04, 0.6, L * 0.4, s * (W / 2 + 0.01), 1.2, L * 0.15, grille);
        box(`side${s}`, 0.06, 0.78, L * 0.55, s * (W / 2 + 0.005), 1.32, L * 0.14, canopy).scaling.y = 0.15;
      }
      box("head", 0.22, 0.14, 0.05, 0, 0.92, -L / 2 + 0.01, lamp);
      for (const s of [-1, 1]) box(`tail${s}`, 0.14, 0.1, 0.05, s * (W / 2 - 0.12), 0.68, L / 2 - 0.08, tail);
      indicators(W / 2, 1.05, -L * 0.3, L / 2 - 0.06);
      wheel(0, -spec.wheelbase / 2 - 0.15, r, 0.14, true);
      for (const s of [-1, 1]) wheel(s * (W / 2 - 0.08), spec.wheelbase / 2 - 0.15, r, 0.16, false);
    }
    for (const m of this.meshes) {
      m.isPickable = false;
      m.receiveShadows = true;
      shadows.addCaster(m);
    }
  }

  /** Pose and animate: wheels roll with `speed` and the front steers by `steer`. */
  update(x: number, z: number, yaw: number, steer: number, speed: number, dt: number): void {
    this.root.position.set(x, 0, z);
    Quaternion.RotationYawPitchRollToRef(yaw, 0, 0, this.root.rotationQuaternion!);
    const r = this.wheels[0]?.radius ?? 0.3;
    // Rolling forward (−Z) spins the wheel about +X by a negative angle.
    this.spinAngle = (this.spinAngle - (speed * dt) / r) % (Math.PI * 2);
    for (const w of this.wheels) {
      w.spin.rotation.x = this.spinAngle;
      if (w.steer) w.steer.rotation.y = steer;
    }
  }

  /** Brake lights and the blinking indicator (−1 left, 1 right) at time `tMs`. */
  setLights(brake: boolean, indicator: number, tMs: number): void {
    const blinkOn = indicator !== 0 && tMs % INDICATOR_PERIOD_MS < INDICATOR_PERIOD_MS / 2;
    const state = `${brake}|${blinkOn ? indicator : 0}`;
    if (state === this.lightState) return;
    this.lightState = state;
    this.tailMat.emissiveColor = brake ? new Color3(1.0, 0.06, 0.04) : new Color3(0.12, 0.0, 0.0);
    const amber = new Color3(1.0, 0.55, 0.05);
    this.blinkL.emissiveColor = blinkOn && indicator < 0 ? amber : Color3.Black();
    this.blinkR.emissiveColor = blinkOn && indicator > 0 ? amber : Color3.Black();
  }

  /** Current brake / indicator lamp state (for tests). */
  get lights(): { brake: boolean; left: boolean; right: boolean } {
    return {
      brake: this.tailMat.emissiveColor.r > 0.5,
      left: this.blinkL.emissiveColor.r > 0.5,
      right: this.blinkR.emissiveColor.r > 0.5,
    };
  }

  dispose(): void {
    this.root.dispose(false, true);
  }
}

export function modelLabel(model: VehicleModel): string {
  return model === "car" ? "car" : model === "bus" ? "bus" : "CNG";
}
