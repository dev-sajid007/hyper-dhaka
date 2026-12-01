import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { NullEngine, Scene } from "@babylonjs/core";
import type { SignalLight, SignalPlan, TrafficJunction } from "@hyper-dhaka/game-types";
import { describe, expect, it } from "vitest";
import { remainingMs, SignalHeads, signalLight } from "./signals";

interface Fixture {
  plans: SignalPlan[];
  samples: { plan: number; phase: number; tMs: number; light: SignalLight; remainingMs: number }[];
}

const fixture = JSON.parse(
  readFileSync(fileURLToPath(new URL("../../../../crates/game-protocol/fixtures/signal_timing.json", import.meta.url)), "utf8"),
) as Fixture;

describe("signal timing", () => {
  it("matches the Rust plan exactly", () => {
    expect(fixture.samples.length).toBeGreaterThan(100);
    for (const s of fixture.samples) {
      const plan = fixture.plans[s.plan]!;
      expect(signalLight(plan, s.phase, s.tMs), JSON.stringify(s)).toBe(s.light);
      expect(remainingMs(plan, s.phase, s.tMs), JSON.stringify(s)).toBe(s.remainingMs);
    }
  });

  it("lights heads by phase", () => {
    const engine = new NullEngine();
    const scene = new Scene(engine);
    const plan: SignalPlan = { phases: 2, greenMs: 1000, amberMs: 300, allRedMs: 200, offsetMs: 0 };
    const junction: TrafficJunction = {
      id: 0,
      center: [0, 0],
      control: "signal",
      signal: plan,
      heads: [
        { position: [3, 4], yaw: 0, phase: 0 },
        { position: [-3, 4], yaw: Math.PI / 2, phase: 1 },
      ],
    };
    const heads = new SignalHeads(scene, { addCaster: () => {} }, [junction, { ...junction, signal: null, heads: [] }]);
    expect(heads.count).toBe(2);
    heads.update(100);
    expect(heads.shown()).toEqual(["green", "red"]);
    heads.update(1100);
    expect(heads.shown()).toEqual(["amber", "red"]);
    heads.update(1600);
    expect(heads.shown()).toEqual(["red", "green"]);
    heads.dispose();
    engine.dispose();
  });
});
