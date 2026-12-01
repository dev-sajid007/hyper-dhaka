// Replays the server vehicle trajectory (crates/game-vehicle/tests/parity.rs)
// through the client driving model on open ground.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { VehicleSpec } from "@hyper-dhaka/game-types";
import { describe, expect, it } from "vitest";
import { capsuleOf, controlsOf, drive, settle, stepVehicle, type Controls, type VehicleState } from "./drive";

interface Step {
  controls: Controls;
  position: [number, number];
  yaw: number;
  speed: number;
  steer: number;
}
const fixture = JSON.parse(
  readFileSync(fileURLToPath(new URL("../../../../crates/game-vehicle/fixtures/parity_open_ground.json", import.meta.url)), "utf8"),
) as { tickRate: number; runs: { spec: VehicleSpec; start: [number, number]; steps: Step[] }[] };

const open = { groundHalfExtent: 200, obstacles: [] };

describe("client vehicle model matches the server", () => {
  for (const run of fixture.runs) {
    it(`replays the ${run.spec.model} trajectory`, () => {
      const dt = 1 / fixture.tickRate;
      let k: VehicleState = { x: run.start[0], z: run.start[1], yaw: 0, speed: 0, steer: 0 };
      let worstPos = 0;
      let worstYaw = 0;
      let worstSpeed = 0;
      for (const st of run.steps) {
        const n = stepVehicle(run.spec, k, st.controls, open, dt, null);
        worstPos = Math.max(worstPos, Math.hypot(n.x - st.position[0], n.z - st.position[1]));
        worstYaw = Math.max(worstYaw, Math.abs(n.yaw - st.yaw));
        worstSpeed = Math.max(worstSpeed, Math.abs(n.speed - st.speed));
        k = { x: st.position[0], z: st.position[1], yaw: st.yaw, speed: st.speed, steer: st.steer };
      }
      expect(worstPos).toBeLessThan(0.002);
      expect(worstYaw).toBeLessThan(1e-4);
      expect(worstSpeed).toBeLessThan(0.002);
    });
  }

  it("model basics", () => {
    const car = fixture.runs[0]!.spec;
    expect(capsuleOf(car).radius).toBeCloseTo(car.width / 2);
    expect(controlsOf({ moveX: 2, moveZ: -3, jump: true })).toEqual({ throttle: -1, steer: 1, handbrake: true });
    const p = drive(car, { x: 0, z: 0, yaw: 0, speed: 0, steer: 0 }, { throttle: 1, steer: 0, handbrake: false }, 1 / 30);
    expect(p.dz).toBeLessThan(0);
    const s = settle({ x: 0, z: 0, yaw: 0, speed: 10, steer: 0 }, { ...p, speed: 10 }, 0, 0, 0, 1 / 30);
    expect(s.speed).toBe(0);
  });
});

describe("client vehicle collision", () => {
  const car = fixture.runs[0]!.spec;
  it("stops at a wall and never passes through", () => {
    const wall = { center: { x: 0, y: 1.5, z: -10 }, halfExtents: { x: 8, y: 1.5, z: 0.5 } };
    const w = { groundHalfExtent: 50, obstacles: [wall] };
    let k: VehicleState = { x: 0, z: -3, yaw: 0, speed: 0, steer: 0 };
    for (let i = 0; i < 90; i++) k = stepVehicle(car, k, { throttle: 1, steer: 0, handbrake: false }, w, 1 / 30, null);
    // Nose = centre − 2.1 m must stay south of the wall face (z = −9.5).
    expect(k.z - 2.1).toBeGreaterThan(-9.5 - 0.05);
    expect(k.speed).toBeLessThan(0.5);
  });

  it("stops at a pedestrian", () => {
    const w = { groundHalfExtent: 50, obstacles: [], players: [{ x: 0, y: 0, z: -8 }] };
    let k: VehicleState = { x: 0, z: 0, yaw: 0, speed: 0, steer: 0 };
    for (let i = 0; i < 90; i++) k = stepVehicle(car, k, { throttle: 0.5, steer: 0, handbrake: false }, w, 1 / 30, null);
    expect(Math.hypot(k.x, k.z + 8)).toBeGreaterThan(1.2);
  });
});
