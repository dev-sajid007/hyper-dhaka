// PBR materials for map layers, built from the generated texture set
// (`public/assets/index.json`, produced by `cargo run -p game-assets`).
import {
  Color3,
  Constants,
  PBRMaterial,
  StandardMaterial,
  Texture,
  type Material,
  type Scene,
} from "@babylonjs/core";

export interface TextureInfo {
  albedo: string;
  normal: string | null;
  widthM: number;
  heightM: number;
}

export interface SkyInfo {
  sunDirection: [number, number, number];
  sunColor: [number, number, number];
  sunIntensity: number;
  horizonColor: [number, number, number];
}

export interface AssetIndex {
  textures: Record<string, TextureInfo>;
  sky: string;
  skyInfo: SkyInfo;
}

export const ASSET_BASE = "/assets/";

export async function fetchAssetIndex(base = ASSET_BASE): Promise<AssetIndex> {
  const res = await fetch(`${base}index.json`, { cache: "no-cache" });
  if (!res.ok) throw new Error(`GET ${base}index.json failed: ${res.status}`);
  const idx = (await res.json()) as AssetIndex;
  if (!idx.textures || typeof idx.sky !== "string" || !idx.skyInfo) throw new Error("invalid asset index");
  return idx;
}

interface LayerSpec {
  texture: string | null;
  roughness: number;
  albedo?: [number, number, number];
  normalStrength?: number;
}

/** Layer name (GLB mesh name) → surface. */
export const LAYERS: Record<string, LayerSpec> = {
  ground: { texture: "ground", roughness: 0.95 },
  grass: { texture: "grass", roughness: 0.95 },
  water: { texture: null, roughness: 0.06, albedo: [0.1, 0.19, 0.22] },
  roads: { texture: "asphalt", roughness: 0.88 },
  markings: { texture: null, roughness: 0.6 },
  sidewalks: { texture: "pavers", roughness: 0.85 },
  facade_residential: { texture: "facade_residential", roughness: 0.82 },
  facade_shop: { texture: "facade_shop", roughness: 0.6 },
  facade_office: { texture: "facade_office", roughness: 0.22 },
  facade_plain: { texture: "facade_plain", roughness: 0.9 },
  roofs: { texture: "roof", roughness: 0.9 },
  metro: { texture: "concrete", roughness: 0.85 },
  props: { texture: "concrete", roughness: 0.75 },
  vegetation: { texture: null, roughness: 0.9 },
};

/** Map layers whose meshes cast sun shadows. */
export const CASTER_LAYERS = new Set([
  "facade_residential",
  "facade_shop",
  "facade_office",
  "facade_plain",
  "roofs",
  "metro",
  "props",
  "vegetation",
]);

/** Babylon may suffix glTF mesh names (e.g. `_primitive0`); match the longest known layer prefix. */
export function layerOf(meshName: string): string | null {
  let best: string | null = null;
  for (const name of [...Object.keys(LAYERS), "contact_shadow"]) {
    if ((meshName === name || meshName.startsWith(`${name}_`)) && (!best || name.length > best.length)) best = name;
  }
  return best;
}

export class MaterialLibrary {
  private readonly materials = new Map<string, Material>();
  private readonly textures: Texture[] = [];
  readonly contactShadow: StandardMaterial;

  constructor(
    private readonly scene: Scene,
    private readonly index: AssetIndex,
    private readonly base = ASSET_BASE,
  ) {
    // Contact shadows are multiplied onto what is beneath: vertex colour is
    // the darkening factor (white = none). Unlit and unfogged.
    const shadow = new StandardMaterial("contact-shadow", scene);
    shadow.diffuseColor = Color3.White();
    shadow.specularColor = Color3.Black();
    shadow.disableLighting = true;
    shadow.fogEnabled = false;
    shadow.alphaMode = Constants.ALPHA_MULTIPLY;
    shadow.alpha = 0.999; // routes the mesh through the blended pass
    shadow.zOffset = -2;
    shadow.disableDepthWrite = true;
    this.contactShadow = shadow;
  }

  private texture(file: string, srgb: boolean): Texture {
    // glTF UV convention (v = 0 at the top): do not flip on upload.
    const t = new Texture(`${this.base}${file}`, this.scene, false, false, Texture.TRILINEAR_SAMPLINGMODE);
    t.gammaSpace = srgb;
    t.wrapU = Texture.WRAP_ADDRESSMODE;
    t.wrapV = Texture.WRAP_ADDRESSMODE;
    this.textures.push(t);
    return t;
  }

  /** Material for a GLB mesh, or null for unknown layers. */
  forMesh(meshName: string): Material | null {
    const layer = layerOf(meshName);
    if (!layer) return null;
    if (layer === "contact_shadow") return this.contactShadow;
    return this.forLayer(layer);
  }

  forLayer(layer: string, uvScale?: [number, number]): Material {
    const key = uvScale ? `${layer}@${uvScale.join("x")}` : layer;
    const existing = this.materials.get(key);
    if (existing) return existing;
    const spec = LAYERS[layer] ?? { texture: null, roughness: 0.9 };
    const m = new PBRMaterial(`map-${key}`, this.scene);
    m.metallic = 0;
    m.roughness = spec.roughness;
    m.albedoColor = spec.albedo ? Color3.FromArray(spec.albedo) : Color3.White();
    const info = spec.texture ? this.index.textures[spec.texture] : undefined;
    if (info) {
      const albedo = this.texture(info.albedo, true);
      if (uvScale) {
        albedo.uScale = uvScale[0];
        albedo.vScale = uvScale[1];
      }
      m.albedoTexture = albedo;
      if (info.normal) {
        const n = this.texture(info.normal, false);
        if (uvScale) {
          n.uScale = uvScale[0];
          n.vScale = uvScale[1];
        }
        m.bumpTexture = n;
        // Normal maps are authored in the glTF/OpenGL convention.
        m.invertNormalMapX = false;
        m.invertNormalMapY = false;
      }
    }
    this.materials.set(key, m);
    return m;
  }

  setAnisotropy(level: number): void {
    for (const t of this.textures) t.anisotropicFilteringLevel = level;
  }
}
