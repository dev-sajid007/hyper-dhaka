// Graphics presets. Values are starting points to be tuned with profiling
// (SPEC §8): Medium targets 60 FPS at 1080p on a suitable desktop GPU, Low
// targets 30 FPS.

export type PresetName = "low" | "medium" | "high" | "ultra";
export const PRESET_NAMES: readonly PresetName[] = ["low", "medium", "high", "ultra"];

export interface GraphicsPreset {
  name: PresetName;
  label: string;
  /** Cascaded shadow maps; `cascades: 0` disables shadows. */
  shadows: { cascades: number; mapSize: number; maxDistance: number };
  /** Chunks nearer than this render full detail (LOD0); farther use LOD1 (m). */
  lod0Radius: number;
  /** Chunk streaming radius (m). */
  loadRadius: number;
  /** Camera far plane (m). */
  drawDistance: number;
  fogDensity: number;
  fxaa: boolean;
  msaaSamples: number;
  ssao: boolean;
  /** Frame-rate the dynamic resolution controller aims for. */
  targetFps: number;
  /** Hardware scaling bounds (1 = native, 2 = half resolution). */
  minScaling: number;
  maxScaling: number;
  anisotropy: number;
  /** Most pedestrians drawn as full characters (nearest first). */
  npcAvatars: number;
}

export const PRESETS: Record<PresetName, GraphicsPreset> = {
  low: {
    name: "low",
    label: "Low",
    shadows: { cascades: 0, mapSize: 0, maxDistance: 0 },
    lod0Radius: 60,
    loadRadius: 160,
    drawDistance: 260,
    fogDensity: 0.0075,
    fxaa: false,
    msaaSamples: 1,
    ssao: false,
    targetFps: 30,
    minScaling: 1.25,
    maxScaling: 2,
    anisotropy: 1,
    npcAvatars: 12,
  },
  medium: {
    name: "medium",
    label: "Medium",
    shadows: { cascades: 2, mapSize: 1024, maxDistance: 90 },
    lod0Radius: 120,
    loadRadius: 200,
    drawDistance: 350,
    fogDensity: 0.0055,
    fxaa: true,
    msaaSamples: 1,
    ssao: false,
    targetFps: 60,
    minScaling: 1,
    maxScaling: 1.75,
    anisotropy: 4,
    npcAvatars: 24,
  },
  high: {
    name: "high",
    label: "High",
    shadows: { cascades: 3, mapSize: 2048, maxDistance: 140 },
    lod0Radius: 180,
    loadRadius: 240,
    drawDistance: 450,
    fogDensity: 0.0045,
    fxaa: true,
    msaaSamples: 4,
    ssao: false,
    targetFps: 60,
    minScaling: 1,
    maxScaling: 1.5,
    anisotropy: 8,
    npcAvatars: 40,
  },
  ultra: {
    name: "ultra",
    label: "Ultra",
    shadows: { cascades: 4, mapSize: 4096, maxDistance: 220 },
    lod0Radius: 260,
    loadRadius: 300,
    drawDistance: 600,
    fogDensity: 0.004,
    fxaa: true,
    msaaSamples: 4,
    ssao: true,
    targetFps: 60,
    minScaling: 1,
    maxScaling: 1.25,
    anisotropy: 16,
    npcAvatars: 64,
  },
};

export const STORAGE_KEY = "hyper-dhaka.graphics";

function isPreset(v: unknown): v is PresetName {
  return typeof v === "string" && (PRESET_NAMES as readonly string[]).includes(v);
}

/** URL `?gfx=` wins, then the stored choice, then a hardware-based default. */
export function choosePreset(query: string | null, stored: string | null, hints: { cores: number; mobile: boolean }): PresetName {
  if (isPreset(query)) return query;
  if (isPreset(stored)) return stored;
  if (hints.mobile || hints.cores <= 4) return "low";
  return "medium";
}

export function readStoredPreset(): string | null {
  try {
    return window.localStorage.getItem(STORAGE_KEY);
  } catch {
    return null;
  }
}

export function storePreset(name: PresetName): void {
  try {
    window.localStorage.setItem(STORAGE_KEY, name);
  } catch {
    // Private mode or blocked storage: the choice just is not remembered.
  }
}
