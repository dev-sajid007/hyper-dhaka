// Babylon scene for the M01 test map: right-handed, Y-up, metres.
import {
  Color3,
  Color4,
  DirectionalLight,
  HemisphericLight,
  Mesh,
  MeshBuilder,
  Quaternion,
  Scene,
  ShadowGenerator,
  StandardMaterial,
  TransformNode,
  UniversalCamera,
  Vector3,
  type AbstractEngine,
} from "@babylonjs/core";
import type { MovementConfig, WorldConfig } from "@hyper-dhaka/game-types";

export interface WorldScene {
  scene: Scene;
  camera: UniversalCamera;
  shadows: ShadowGenerator;
}

function material(scene: Scene, name: string, color: Color3): StandardMaterial {
  const m = new StandardMaterial(name, scene);
  m.diffuseColor = color;
  m.specularColor = new Color3(0.05, 0.05, 0.05);
  return m;
}

export function createWorldScene(engine: AbstractEngine, world: WorldConfig): WorldScene {
  const scene = new Scene(engine);
  scene.useRightHandedSystem = true;
  scene.clearColor = new Color4(0.62, 0.74, 0.86, 1);
  scene.ambientColor = new Color3(0.3, 0.3, 0.3);

  const hemi = new HemisphericLight("sky", new Vector3(0, 1, 0), scene);
  hemi.intensity = 0.55;
  hemi.groundColor = new Color3(0.35, 0.3, 0.25);

  const sun = new DirectionalLight("sun", new Vector3(-0.4, -1, -0.3).normalize(), scene);
  sun.position = new Vector3(40, 60, 30);
  sun.intensity = 1.1;
  const shadows = new ShadowGenerator(2048, sun);
  shadows.usePercentageCloserFiltering = true;
  shadows.bias = 0.0005;

  const g = world.groundHalfExtent;
  const ground = MeshBuilder.CreateGround("ground", { width: 2 * g, height: 2 * g, subdivisions: 4 }, scene);
  ground.material = material(scene, "asphalt", new Color3(0.32, 0.33, 0.34));
  ground.receiveShadows = true;

  // Lane markings for a sense of scale and speed.
  const markMat = material(scene, "marking", new Color3(0.9, 0.85, 0.6));
  for (let z = -g + 5; z < g; z += 10) {
    const m = MeshBuilder.CreateGround(`mark${z}`, { width: 0.25, height: 3 }, scene);
    m.position.set(0, 0.01, z);
    m.material = markMat;
  }

  const wallMat = material(scene, "wall", new Color3(0.78, 0.72, 0.62));
  const pillarMat = material(scene, "pillar", new Color3(0.68, 0.68, 0.7));
  world.obstacles.forEach((o, i) => {
    const box = MeshBuilder.CreateBox(
      `obstacle${i}`,
      { width: o.halfExtents.x * 2, height: o.halfExtents.y * 2, depth: o.halfExtents.z * 2 },
      scene,
    );
    box.position.set(o.center.x, o.center.y, o.center.z);
    box.material = o.halfExtents.y >= 3 && o.halfExtents.x <= 1.5 ? pillarMat : wallMat;
    box.receiveShadows = true;
    shadows.addShadowCaster(box);
    box.freezeWorldMatrix();
  });

  const camera = new UniversalCamera("camera", new Vector3(0, 5, 20), scene);
  camera.inputs.clear();
  camera.minZ = 0.1;
  camera.maxZ = 500;
  camera.fov = 1.0;

  return { scene, camera, shadows };
}

/** Capsule avatar with a nose marker on its forward (−Z) side. */
export function createAvatar(scene: Scene, shadows: ShadowGenerator, name: string, movement: MovementConfig, color: Color3): TransformNode {
  const root = new TransformNode(name, scene);
  root.rotationQuaternion = Quaternion.Identity();
  const height = 2 * (movement.capsuleRadius + movement.capsuleHalfHeight);
  const body = MeshBuilder.CreateCapsule(`${name}-body`, { height, radius: movement.capsuleRadius, tessellation: 16 }, scene);
  body.position.y = height / 2;
  body.parent = root;
  body.material = material(scene, `${name}-mat`, color);
  const nose = MeshBuilder.CreateBox(`${name}-nose`, { width: 0.2, height: 0.12, depth: 0.25 }, scene);
  nose.position.set(0, height * 0.8, -movement.capsuleRadius);
  nose.parent = root;
  nose.material = material(scene, `${name}-nose-mat`, new Color3(0.1, 0.1, 0.12));
  for (const m of [body, nose] as Mesh[]) shadows.addShadowCaster(m);
  return root;
}
