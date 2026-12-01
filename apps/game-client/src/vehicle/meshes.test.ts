// Headless smoke test for the procedural vehicle meshes (Babylon NullEngine).
import { NullEngine, Scene, type AbstractMesh } from "@babylonjs/core";
import type { VehicleSpec } from "@hyper-dhaka/game-types";
import { describe, expect, it } from "vitest";
import { VehicleMesh } from "./meshes";

const spec = (model: "car" | "cng" | "bus", length: number, width: number, wheelbase: number): VehicleSpec => ({
  model,
  length,
  width,
  height: 1.6,
  wheelbase,
  maxSpeed: 10,
  maxReverse: 3,
  acceleration: 3,
  brake: 7,
  drag: 1,
  handbrake: 9,
  steerMax: 0.6,
  steerRate: 3,
});

describe("vehicle meshes", () => {
  for (const [s, wheels] of [
    [spec("car", 4.2, 1.75, 2.6), 4],
    [spec("cng", 2.7, 1.35, 1.9), 3],
    [spec("bus", 10.5, 2.5, 5.6), 4],
  ] as const) {
    it(`builds a ${s.model} that fits its footprint and animates`, () => {
      const engine = new NullEngine();
      const scene = new Scene(engine);
      scene.useRightHandedSystem = true;
      const casters: AbstractMesh[] = [];
      const v = new VehicleMesh(scene, { addCaster: (m) => casters.push(m) }, 7, s);
      expect(casters.length).toBeGreaterThan(10);
      const tyres = scene.meshes.filter((m) => m.name.endsWith("-tyre"));
      expect(tyres.length).toBe(wheels);
      // Everything stays within the collision footprint (+ mirrors) and on the ground.
      v.update(0, 0, 0, 0, 0, 0);
      for (const m of casters) {
        m.computeWorldMatrix(true);
        const bb = m.getBoundingInfo().boundingBox;
        expect(Math.abs(bb.minimumWorld.z)).toBeLessThanOrEqual(s.length / 2 + 0.05);
        expect(Math.abs(bb.maximumWorld.z)).toBeLessThanOrEqual(s.length / 2 + 0.05);
        expect(Math.max(Math.abs(bb.minimumWorld.x), Math.abs(bb.maximumWorld.x))).toBeLessThanOrEqual(s.width / 2 + 0.15);
        expect(bb.minimumWorld.y).toBeGreaterThanOrEqual(-0.01);
      }
      // Driving forward turns the wheels and steering turns the front wheel(s).
      v.update(3, -4, 1.2, 0.4, 5, 0.1);
      expect(v.root.position.x).toBe(3);
      const front = scene.transformNodes.filter((t) => t.name === "vehicle-7-steer" && t.rotation.y !== 0);
      expect(front.length).toBe(s.model === "cng" ? 1 : 2);
      // Brake lights and a blinking right indicator.
      v.setLights(true, 1, 100);
      expect(v.lights).toEqual({ brake: true, left: false, right: true });
      v.setLights(true, 1, 500);
      expect(v.lights.right).toBe(false);
      v.setLights(false, -1, 1400);
      expect(v.lights).toEqual({ brake: false, left: true, right: false });
      v.dispose();
      expect(scene.meshes.length).toBe(0);
      engine.dispose();
    });
  }
});
