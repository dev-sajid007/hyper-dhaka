// Traffic signals. Timing mirrors `SignalPlan::light` in
// crates/game-protocol/src/traffic.rs exactly (integer milliseconds, server
// time = tick · 1000 / tickRate), so every client shows the same lights
// without any network traffic.
import {
  Color3,
  MeshBuilder,
  PBRMaterial,
  StandardMaterial,
  TransformNode,
  type AbstractMesh,
  type Mesh,
  type Scene,
} from "@babylonjs/core";
import type { SignalLight, SignalPlan, TrafficJunction } from "@hyper-dhaka/game-types";

export function cycleMs(p: SignalPlan): number {
  return p.phases * (p.greenMs + p.amberMs + p.allRedMs);
}

export function signalLight(p: SignalPlan, phase: number, tMs: number): SignalLight {
  const cycle = cycleMs(p);
  if (cycle === 0 || phase >= p.phases) return "red";
  const slot = p.greenMs + p.amberMs + p.allRedMs;
  const t = (Math.floor(tMs) + p.offsetMs) % cycle;
  if (Math.floor(t / slot) !== phase) return "red";
  const within = t % slot;
  if (within < p.greenMs) return "green";
  if (within < p.greenMs + p.amberMs) return "amber";
  return "red";
}

export function remainingMs(p: SignalPlan, phase: number, tMs: number): number {
  const cycle = cycleMs(p);
  if (cycle === 0 || phase >= p.phases) return Number.MAX_SAFE_INTEGER;
  const slot = p.greenMs + p.amberMs + p.allRedMs;
  const t = (Math.floor(tMs) + p.offsetMs) % cycle;
  const start = phase * slot;
  const g = start + p.greenMs;
  const a = g + p.amberMs;
  if (t >= start && t < g) return g - t;
  if (t >= g && t < a) return a - t;
  return (start + cycle - t) % cycle;
}

export interface CasterSink {
  addCaster(mesh: AbstractMesh): void;
}

interface Head {
  plan: SignalPlan;
  phase: number;
  lamps: Record<SignalLight, Mesh>;
  shown: SignalLight | null;
}

const LAMP_COLOURS: Record<SignalLight, Color3> = {
  red: new Color3(1.0, 0.08, 0.05),
  amber: new Color3(1.0, 0.6, 0.05),
  green: new Color3(0.1, 1.0, 0.35),
};

/** Poles with three-lamp heads at every signalised approach. */
export class SignalHeads {
  private readonly heads: Head[] = [];
  private readonly root: TransformNode;
  private readonly lit: Record<SignalLight, StandardMaterial>;
  private readonly dim: Record<SignalLight, StandardMaterial>;

  constructor(scene: Scene, shadows: CasterSink, junctions: TrafficJunction[]) {
    this.root = new TransformNode("signals", scene);
    const lamp = (name: string, c: Color3, on: boolean) => {
      const m = new StandardMaterial(`signal-${name}-${on ? "on" : "off"}`, scene);
      m.diffuseColor = on ? c : c.scale(0.12);
      m.emissiveColor = on ? c : c.scale(0.05);
      m.specularColor = new Color3(0.2, 0.2, 0.2);
      m.disableLighting = on;
      return m;
    };
    const lights: SignalLight[] = ["red", "amber", "green"];
    this.lit = Object.fromEntries(lights.map((l) => [l, lamp(l, LAMP_COLOURS[l], true)])) as Record<SignalLight, StandardMaterial>;
    this.dim = Object.fromEntries(lights.map((l) => [l, lamp(l, LAMP_COLOURS[l], false)])) as Record<SignalLight, StandardMaterial>;
    const metal = new PBRMaterial("signal-pole", scene);
    metal.albedoColor = new Color3(0.32, 0.34, 0.33);
    metal.roughness = 0.6;
    metal.metallic = 0.5;
    const housing = new PBRMaterial("signal-housing", scene);
    housing.albedoColor = new Color3(0.06, 0.06, 0.06);
    housing.roughness = 0.7;

    let n = 0;
    for (const j of junctions) {
      if (!j.signal) continue;
      for (const h of j.heads) {
        const node = new TransformNode(`signal-${n}`, scene);
        node.parent = this.root;
        node.position.set(h.position[0], 0, h.position[1]);
        node.rotation.y = h.yaw;
        const pole = MeshBuilder.CreateCylinder(`signal-${n}-pole`, { diameter: 0.14, height: 3.4, tessellation: 10 }, scene);
        pole.position.y = 1.7;
        pole.parent = node;
        pole.material = metal;
        const box = MeshBuilder.CreateBox(`signal-${n}-box`, { width: 0.36, height: 1.0, depth: 0.28 }, scene);
        box.position.set(0, 3.2, 0);
        box.parent = node;
        box.material = housing;
        const lamps = {} as Record<SignalLight, Mesh>;
        lights.forEach((l, k) => {
          const m = MeshBuilder.CreateDisc(`signal-${n}-${l}`, { radius: 0.12, tessellation: 16 }, scene);
          // Discs face −Z locally: towards approaching traffic.
          m.position.set(0, 3.5 - k * 0.3, -0.145);
          m.rotation.y = Math.PI;
          m.parent = node;
          m.material = this.dim[l];
          lamps[l] = m;
        });
        for (const m of [pole, box]) {
          m.isPickable = false;
          shadows.addCaster(m);
        }
        for (const m of Object.values(lamps)) m.isPickable = false;
        this.heads.push({ plan: j.signal, phase: h.phase, lamps, shown: null });
        n += 1;
      }
    }
  }

  get count(): number {
    return this.heads.length;
  }

  /** Light every head for server time `serverMs`. */
  update(serverMs: number): void {
    for (const h of this.heads) {
      const now = signalLight(h.plan, h.phase, serverMs);
      if (now === h.shown) continue;
      if (h.shown) h.lamps[h.shown].material = this.dim[h.shown];
      h.lamps[now].material = this.lit[now];
      h.shown = now;
    }
  }

  /** Lights currently shown (for tests and the debug hook). */
  shown(): (SignalLight | null)[] {
    return this.heads.map((h) => h.shown);
  }

  dispose(): void {
    this.root.dispose(false, true);
  }
}
