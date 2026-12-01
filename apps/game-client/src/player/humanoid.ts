// Procedural humanoid built from primitives, posed by the Animator. Stands in
// for a skinned glTF character until M04. Local space: feet at the origin,
// facing −Z, +X to the character's right.
import {
  Color3,
  MeshBuilder,
  Quaternion,
  StandardMaterial,
  TransformNode,
  type Mesh,
  type Scene,
  type ShadowGenerator,
} from "@babylonjs/core";
import type { MovementConfig } from "@hyper-dhaka/game-types";
import type { LimbPose, Pose } from "./animator";

export interface Palette {
  shirt: Color3;
  pants: Color3;
  skin: Color3;
  shoes: Color3;
}

export const PALETTES = {
  local: {
    shirt: new Color3(0.85, 0.3, 0.2),
    pants: new Color3(0.18, 0.2, 0.28),
    skin: new Color3(0.62, 0.45, 0.33),
    shoes: new Color3(0.12, 0.1, 0.09),
  },
  remote: {
    shirt: new Color3(0.2, 0.52, 0.72),
    pants: new Color3(0.3, 0.27, 0.22),
    skin: new Color3(0.55, 0.39, 0.28),
    shoes: new Color3(0.9, 0.9, 0.88),
  },
} satisfies Record<string, Palette>;

interface Limb {
  upper: TransformNode;
  lower: TransformNode;
}

export class Humanoid {
  readonly root: TransformNode;
  private body: TransformNode;
  private hips: TransformNode;
  private spine: TransformNode;
  private head: TransformNode;
  private legL: Limb;
  private legR: Limb;
  private armL: Limb;
  private armR: Limb;
  private hipHeight: number;
  private meshes: Mesh[] = [];
  private opacity = 1;

  constructor(scene: Scene, shadows: ShadowGenerator, name: string, movement: MovementConfig, palette: Palette) {
    const height = 2 * (movement.capsuleRadius + movement.capsuleHalfHeight);
    const k = height / 1.8; // proportions authored for a 1.8 m character
    const mat = (part: string, color: Color3) => {
      const m = new StandardMaterial(`${name}-${part}`, scene);
      m.diffuseColor = color;
      m.specularColor = new Color3(0.06, 0.06, 0.06);
      return m;
    };
    const shirt = mat("shirt", palette.shirt);
    const pants = mat("pants", palette.pants);
    const skin = mat("skin", palette.skin);
    const shoes = mat("shoes", palette.shoes);

    const node = (n: string, parent: TransformNode, x = 0, y = 0, z = 0) => {
      const t = new TransformNode(`${name}-${n}`, scene);
      t.parent = parent;
      t.position.set(x * k, y * k, z * k);
      return t;
    };
    const limbMesh = (n: string, parent: TransformNode, length: number, radius: number, material: StandardMaterial) => {
      const m = MeshBuilder.CreateCapsule(`${name}-${n}`, { height: length * k, radius: radius * k, tessellation: 10 }, scene);
      m.parent = parent;
      m.position.y = (-length / 2) * k;
      m.material = material;
      this.meshes.push(m);
      return m;
    };

    this.root = new TransformNode(name, scene);
    this.root.rotationQuaternion = Quaternion.Identity();
    this.body = node("body", this.root);
    this.hipHeight = 0.93 * k;
    this.hips = node("hips", this.body, 0, 0.93);

    const pelvis = MeshBuilder.CreateBox(`${name}-pelvis`, { width: 0.32 * k, height: 0.16 * k, depth: 0.2 * k }, scene);
    pelvis.parent = this.hips;
    pelvis.material = pants;
    this.meshes.push(pelvis);

    this.spine = node("spine", this.hips, 0, 0.05);
    const torso = MeshBuilder.CreateCapsule(`${name}-torso`, { height: 0.56 * k, radius: 0.17 * k, tessellation: 12 }, scene);
    torso.parent = this.spine;
    torso.position.y = 0.25 * k;
    torso.scaling.set(1.05, 1, 0.68);
    torso.material = shirt;
    this.meshes.push(torso);

    this.head = node("neck", this.spine, 0, 0.52);
    const neck = limbMesh("neckmesh", this.head, 0.06, 0.05, skin);
    neck.position.y = 0.02 * k;
    const head = MeshBuilder.CreateSphere(`${name}-head`, { diameter: 0.23 * k, segments: 12 }, scene);
    head.parent = this.head;
    head.position.y = 0.14 * k;
    head.scaling.set(0.9, 1, 0.95);
    head.material = skin;
    this.meshes.push(head);
    const hair = MeshBuilder.CreateSphere(`${name}-hair`, { diameter: 0.24 * k, segments: 10, slice: 0.5 }, scene);
    hair.parent = this.head;
    hair.position.set(0, 0.16 * k, 0.01 * k);
    hair.scaling.set(0.92, 0.9, 0.98);
    hair.material = mat("hair", new Color3(0.08, 0.06, 0.05));
    this.meshes.push(hair);
    const nose = MeshBuilder.CreateBox(`${name}-nose`, { width: 0.03 * k, height: 0.04 * k, depth: 0.04 * k }, scene);
    nose.parent = this.head;
    nose.position.set(0, 0.13 * k, -0.11 * k);
    nose.material = skin;
    this.meshes.push(nose);

    const makeLeg = (side: "L" | "R", x: number): Limb => {
      const hip = node(`hip${side}`, this.hips, x, -0.02);
      limbMesh(`thigh${side}`, hip, 0.44, 0.075, pants);
      const knee = node(`knee${side}`, hip, 0, -0.44);
      limbMesh(`shin${side}`, knee, 0.44, 0.06, pants);
      const foot = MeshBuilder.CreateBox(`${name}-foot${side}`, { width: 0.1 * k, height: 0.07 * k, depth: 0.24 * k }, scene);
      foot.parent = knee;
      foot.position.set(0, -0.43 * k, -0.05 * k);
      foot.material = shoes;
      this.meshes.push(foot);
      return { upper: hip, lower: knee };
    };
    const makeArm = (side: "L" | "R", x: number): Limb => {
      const shoulder = node(`shoulder${side}`, this.spine, x, 0.47);
      limbMesh(`upperarm${side}`, shoulder, 0.3, 0.055, shirt);
      const elbow = node(`elbow${side}`, shoulder, 0, -0.3);
      limbMesh(`forearm${side}`, elbow, 0.27, 0.045, skin);
      const hand = MeshBuilder.CreateSphere(`${name}-hand${side}`, { diameter: 0.09 * k, segments: 6 }, scene);
      hand.parent = elbow;
      hand.position.y = -0.3 * k;
      hand.material = skin;
      this.meshes.push(hand);
      return { upper: shoulder, lower: elbow };
    };
    this.legL = makeLeg("L", -0.1);
    this.legR = makeLeg("R", 0.1);
    this.armL = makeArm("L", -0.22);
    this.armR = makeArm("R", 0.22);

    for (const m of this.meshes) {
      shadows.addShadowCaster(m);
      m.isPickable = false;
    }
  }

  apply(pose: Pose): void {
    this.body.rotation.z = pose.bank;
    this.hips.position.y = this.hipHeight + pose.hipOffset;
    // Positive lean tips the upper body towards −Z (forward).
    this.spine.rotation.x = -pose.lean;
    this.spine.rotation.y = pose.twist;
    this.head.rotation.x = -pose.headPitch;
    setLeg(this.legL, pose.legL);
    setLeg(this.legR, pose.legR);
    setArm(this.armL, pose.armL, -pose.armSpread);
    setArm(this.armR, pose.armR, pose.armSpread);
  }

  /** Fade the whole figure (1 = opaque), e.g. when the camera is very close. */
  setOpacity(alpha: number): void {
    const a = Math.min(Math.max(alpha, 0), 1);
    if (Math.abs(a - this.opacity) < 0.01) return;
    this.opacity = a;
    for (const m of this.meshes) m.visibility = a;
  }

  dispose(): void {
    this.root.dispose(false, true);
  }
}

// A positive X rotation swings a downward limb towards −Z (forward).
function setLeg(l: Limb, p: LimbPose): void {
  l.upper.rotation.x = p.upper;
  l.lower.rotation.x = -p.lower; // knees fold backwards
}

function setArm(l: Limb, p: LimbPose, spread: number): void {
  l.upper.rotation.x = p.upper;
  l.upper.rotation.z = spread;
  l.lower.rotation.x = p.lower; // elbows fold forwards
}
