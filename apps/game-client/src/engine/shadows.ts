// Cascaded shadow maps for the sun. Remembers every caster so the generator
// can be rebuilt when the graphics preset changes.
import { CascadedShadowGenerator, ShadowGenerator, type AbstractMesh, type DirectionalLight } from "@babylonjs/core";
import type { GraphicsPreset } from "./graphics";

export interface CasterRegistry {
  addCaster(mesh: AbstractMesh): void;
}

export class ShadowManager implements CasterRegistry {
  private gen: CascadedShadowGenerator | null = null;
  private readonly casters = new Set<AbstractMesh>();

  constructor(private readonly light: DirectionalLight) {}

  apply(cfg: GraphicsPreset["shadows"]): void {
    this.gen?.dispose();
    this.gen = null;
    if (cfg.cascades <= 0) {
      this.light.shadowEnabled = false;
      return;
    }
    this.light.shadowEnabled = true;
    const g = new CascadedShadowGenerator(cfg.mapSize, this.light);
    g.numCascades = cfg.cascades;
    g.shadowMaxZ = cfg.maxDistance;
    g.lambda = 0.85;
    g.stabilizeCascades = true;
    g.depthClamp = true;
    g.usePercentageCloserFiltering = true;
    g.filteringQuality = ShadowGenerator.QUALITY_MEDIUM;
    g.bias = 0.004;
    g.normalBias = 0.02;
    g.cascadeBlendPercentage = 0.08;
    for (const m of this.casters) g.addShadowCaster(m, false);
    this.gen = g;
  }

  addCaster(mesh: AbstractMesh): void {
    if (this.casters.has(mesh)) return;
    this.casters.add(mesh);
    this.gen?.addShadowCaster(mesh, false);
    mesh.onDisposeObservable.addOnce(() => this.removeCaster(mesh));
  }

  removeCaster(mesh: AbstractMesh): void {
    this.casters.delete(mesh);
    this.gen?.removeShadowCaster(mesh, false);
  }

  get casterCount(): number {
    return this.casters.size;
  }

  dispose(): void {
    this.gen?.dispose();
    this.casters.clear();
  }
}
