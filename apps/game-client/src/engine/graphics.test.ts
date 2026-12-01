import { describe, expect, it } from "vitest";
import { DynamicResolution } from "./dynamicResolution";
import { choosePreset, PRESET_NAMES, PRESETS } from "./graphics";

describe("graphics presets", () => {
  it("are ordered from cheapest to richest", () => {
    const p = PRESET_NAMES.map((n) => PRESETS[n]);
    for (let i = 1; i < p.length; i++) {
      expect(p[i]!.shadows.cascades).toBeGreaterThanOrEqual(p[i - 1]!.shadows.cascades);
      expect(p[i]!.lod0Radius).toBeGreaterThan(p[i - 1]!.lod0Radius);
      expect(p[i]!.drawDistance).toBeGreaterThan(p[i - 1]!.drawDistance);
      expect(p[i]!.maxScaling).toBeLessThanOrEqual(p[i - 1]!.maxScaling);
    }
    for (const x of p) {
      expect(x.lod0Radius).toBeLessThanOrEqual(x.loadRadius);
      expect(x.minScaling).toBeLessThanOrEqual(x.maxScaling);
    }
    expect(PRESETS.low.targetFps).toBe(30);
    expect(PRESETS.medium.targetFps).toBe(60);
  });

  it("chooses URL, then stored, then hardware default", () => {
    expect(choosePreset("ultra", "low", { cores: 2, mobile: true })).toBe("ultra");
    expect(choosePreset("bogus", "high", { cores: 8, mobile: false })).toBe("high");
    expect(choosePreset(null, null, { cores: 4, mobile: false })).toBe("low");
    expect(choosePreset(null, "nonsense", { cores: 12, mobile: false })).toBe("medium");
  });
});

describe("dynamic resolution", () => {
  const run = (d: DynamicResolution, ms: number, seconds: number) => {
    let last: number | null = null;
    for (let t = 0; t < seconds * 1000; t += ms) {
      const r = d.sample(ms);
      if (r !== null) last = r;
    }
    return last;
  };

  it("drops resolution when frames are slow, within bounds", () => {
    const d = new DynamicResolution(60, 1, 1.5);
    run(d, 30, 5); // 33 FPS against a 60 FPS target
    expect(d.scaling).toBe(1.5);
  });

  it("recovers slowly when there is headroom", () => {
    const d = new DynamicResolution(60, 1, 2);
    run(d, 40, 6);
    expect(d.scaling).toBe(2);
    run(d, 8, 2);
    expect(d.scaling).toBeGreaterThan(1.5);
    expect(d.scaling).toBeLessThan(2);
    run(d, 8, 20);
    expect(d.scaling).toBe(1);
  });

  it("holds steady inside the comfort band and ignores stalls", () => {
    const d = new DynamicResolution(60, 1, 2);
    run(d, 14, 5);
    expect(d.scaling).toBe(1);
    expect(d.sample(5000)).toBeNull();
    d.configure(30, 1.25, 2);
    expect(d.scaling).toBe(1.25);
  });
});
