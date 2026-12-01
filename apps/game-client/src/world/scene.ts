// Babylon scene for the test map: right-handed, Y-up, metres.
import {
  Color3,
  Color4,
  DirectionalLight,
  HemisphericLight,
  MeshBuilder,
  Scene,
  ShadowGenerator,
  StandardMaterial,
  UniversalCamera,
  Vector3,
  type AbstractEngine,
} from "@babylonjs/core";
import type { WorldConfig } from "@hyper-dhaka/game-types";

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
  const isMap = Boolean(world.map);
  scene.clearColor = isMap ? new Color4(0.76, 0.79, 0.8, 1) : new Color4(0.62, 0.74, 0.86, 1);
  if (isMap) {
    // Dhaka haze: hides chunk edges and gives depth.
    scene.fogMode = Scene.FOGMODE_EXP2;
    scene.fogDensity = 0.0045;
    scene.fogColor = new Color3(0.76, 0.79, 0.8);
  }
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
  ground.material = material(scene, "ground", isMap ? new Color3(0.5, 0.48, 0.43) : new Color3(0.32, 0.33, 0.34));
  ground.receiveShadows = true;
  ground.metadata = { cameraBlocker: true };

  // Lane markings for a sense of scale and speed (the test yard only; maps bring their own).
  const markMat = material(scene, "marking", new Color3(0.9, 0.85, 0.6));
  for (let z = -g + 5; z < g && !isMap; z += 10) {
    const m = MeshBuilder.CreateGround(`mark${z}`, { width: 0.25, height: 3 }, scene);
    m.isPickable = false;
    m.position.set(0, 0.01, z);
    m.material = markMat;
  }

  const wallMat = material(scene, "wall", new Color3(0.78, 0.72, 0.62));
  const pillarMat = material(scene, "pillar", new Color3(0.68, 0.68, 0.7));
  const concreteMat = material(scene, "concrete", new Color3(0.6, 0.6, 0.58));
  world.obstacles.forEach((o, i) => {
    const box = MeshBuilder.CreateBox(
      `obstacle${i}`,
      { width: o.halfExtents.x * 2, height: o.halfExtents.y * 2, depth: o.halfExtents.z * 2 },
      scene,
    );
    box.position.set(o.center.x, o.center.y, o.center.z);
    const h = o.halfExtents.y * 2;
    box.material = h < 1 ? concreteMat : o.halfExtents.y >= 3 && o.halfExtents.x <= 1.5 ? pillarMat : wallMat;
    box.metadata = { cameraBlocker: true };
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
