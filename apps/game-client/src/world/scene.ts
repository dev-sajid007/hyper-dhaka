// Babylon scene: right-handed, Y-up, metres. Image-based lighting from the
// generated HDR sky, a sun aligned with it, and PBR ground.
import {
  Color3,
  Color4,
  DirectionalLight,
  HDRCubeTexture,
  HemisphericLight,
  MeshBuilder,
  Scene,
  StandardMaterial,
  UniversalCamera,
  Vector3,
  type AbstractEngine,
  type AbstractMesh,
  type PBRMaterial,
} from "@babylonjs/core";
import type { WorldConfig } from "@hyper-dhaka/game-types";
import { ASSET_BASE, MaterialLibrary, type AssetIndex } from "./materials";

export interface WorldScene {
  scene: Scene;
  camera: UniversalCamera;
  sun: DirectionalLight;
  materials: MaterialLibrary;
  /** Static meshes that should cast shadows (test-yard boxes). */
  staticCasters: AbstractMesh[];
}

function standard(scene: Scene, name: string, color: Color3): StandardMaterial {
  const m = new StandardMaterial(name, scene);
  m.diffuseColor = color;
  m.specularColor = new Color3(0.05, 0.05, 0.05);
  return m;
}

export function createWorldScene(engine: AbstractEngine, world: WorldConfig, assets: AssetIndex): WorldScene {
  const scene = new Scene(engine);
  scene.useRightHandedSystem = true;
  const materials = new MaterialLibrary(scene, assets);
  const sky = assets.skyInfo;
  const haze = Color3.FromArray(sky.horizonColor);
  scene.clearColor = new Color4(haze.r, haze.g, haze.b, 1);
  // Dhaka haze: hides chunk edges and gives depth. Density comes from the preset.
  scene.fogMode = Scene.FOGMODE_EXP2;
  scene.fogDensity = 0.0045;
  scene.fogColor = haze;

  // Image-based lighting: prefiltered for PBR reflections and irradiance.
  const skyUrl = `${ASSET_BASE}${assets.sky}`;
  scene.environmentTexture = new HDRCubeTexture(skyUrl, scene, 256, false, true, false, true);
  scene.environmentIntensity = 0.9;
  const skyboxTexture = new HDRCubeTexture(skyUrl, scene, 512, false, false, false, false);
  const skybox = scene.createDefaultSkybox(skyboxTexture, true, 4000, 0, false);
  if (skybox?.material) (skybox.material as PBRMaterial).fogEnabled = false;
  if (skybox) skybox.isPickable = false;

  // Fill light for StandardMaterial surfaces (test yard); PBR mostly uses IBL.
  const hemi = new HemisphericLight("fill", new Vector3(0, 1, 0), scene);
  hemi.intensity = 0.25;
  hemi.groundColor = new Color3(0.35, 0.3, 0.25);

  const sun = new DirectionalLight("sun", Vector3.FromArray(sky.sunDirection).normalize(), scene);
  sun.position = sun.direction.scale(-120);
  sun.intensity = sky.sunIntensity;
  sun.diffuse = Color3.FromArray(sky.sunColor);
  sun.specular = Color3.FromArray(sky.sunColor);

  const g = world.groundHalfExtent;
  const ground = MeshBuilder.CreateGround("ground", { width: 2 * g, height: 2 * g, subdivisions: 4 }, scene);
  const tile = assets.textures.ground;
  ground.material = tile ? materials.forLayer("ground", [(2 * g) / tile.widthM, (2 * g) / tile.heightM]) : null;
  ground.receiveShadows = true;
  ground.isPickable = false;

  const staticCasters: AbstractMesh[] = [];
  if (!world.map) {
    // Test yard: lane markings and plain boxes.
    const markMat = standard(scene, "marking", new Color3(0.9, 0.85, 0.6));
    for (let z = -g + 5; z < g; z += 10) {
      const m = MeshBuilder.CreateGround(`mark${z}`, { width: 0.25, height: 3 }, scene);
      m.isPickable = false;
      m.position.set(0, 0.03, z);
      m.material = markMat;
    }
  }
  const wallMat = standard(scene, "wall", new Color3(0.78, 0.72, 0.62));
  const pillarMat = standard(scene, "pillar", new Color3(0.68, 0.68, 0.7));
  const concreteMat = standard(scene, "concrete", new Color3(0.6, 0.6, 0.58));
  world.obstacles.forEach((o, i) => {
    const box = MeshBuilder.CreateBox(
      `obstacle${i}`,
      { width: o.halfExtents.x * 2, height: o.halfExtents.y * 2, depth: o.halfExtents.z * 2 },
      scene,
    );
    box.position.set(o.center.x, o.center.y, o.center.z);
    const h = o.halfExtents.y * 2;
    box.material = h < 1 ? concreteMat : o.halfExtents.y >= 3 && o.halfExtents.x <= 1.5 ? pillarMat : wallMat;
    box.receiveShadows = true;
    box.isPickable = false;
    box.freezeWorldMatrix();
    staticCasters.push(box);
  });

  const camera = new UniversalCamera("camera", new Vector3(0, 5, 20), scene);
  camera.inputs.clear();
  camera.minZ = 0.1;
  camera.maxZ = 500;
  camera.fov = 1.0;

  return { scene, camera, sun, materials, staticCasters };
}
