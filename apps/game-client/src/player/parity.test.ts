// Replays the trajectory written by crates/game-player/tests/parity.rs through
// the TypeScript prediction model. Both sides must agree on open ground, or
// prediction will constantly fight reconciliation.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { MovementConfig, WorldConfig } from "@hyper-dhaka/game-types";
import { describe, expect, it } from "vitest";
import { stepMovement, type KinState, type MoveInput } from "./movement";

interface Step {
  input: MoveInput & { seq: number };
  position: [number, number, number];
  velocity: [number, number, number];
  facing: number;
  grounded: boolean;
}

const fixture = JSON.parse(
  readFileSync(fileURLToPath(new URL("../../../../crates/game-player/fixtures/parity_open_ground.json", import.meta.url)), "utf8"),
) as { tickRate: number; movement: MovementConfig; start: [number, number, number]; steps: Step[] };

// Open ground: only the floor matters for this trajectory.
const world: WorldConfig = { name: "parity", groundHalfExtent: 50, obstacles: [], spawnPoints: [] };

describe("client movement matches the authoritative server", () => {
  it("replays the open-ground trajectory", () => {
    const dt = 1 / fixture.tickRate;
    const [x, y, z] = fixture.start;
    let s: KinState = { x, y, z, vx: 0, vy: 0, vz: 0, facing: 0, grounded: true };
    let maxPos = 0;
    let maxFacing = 0;
    let groundedMismatches = 0;
    for (const step of fixture.steps) {
      s = stepMovement(s, step.input, fixture.movement, world, dt);
      const [px, py, pz] = step.position;
      maxPos = Math.max(maxPos, Math.hypot(s.x - px, s.y - py, s.z - pz));
      maxFacing = Math.max(maxFacing, Math.abs(s.facing - step.facing));
      if (s.grounded !== step.grounded) groundedMismatches++;
      // Re-sync like reconciliation would, so one-tick timing differences do not compound.
      s = {
        ...s,
        x: px,
        y: py,
        z: pz,
        vx: step.velocity[0],
        vy: step.velocity[1],
        vz: step.velocity[2],
        facing: step.facing,
        grounded: step.grounded,
      };
    }
    // The server's ground contact comes from an iterative shape cast that
    // leaves feet 0–1 cm above the floor; horizontal motion matches exactly.
    expect(maxPos).toBeLessThan(0.02);
    expect(maxFacing).toBeLessThan(1e-3);
    expect(groundedMismatches).toBeLessThanOrEqual(2);
  });

  it("free-running prediction stays within 5 cm over the whole script", () => {
    const dt = 1 / fixture.tickRate;
    const [x, y, z] = fixture.start;
    let s: KinState = { x, y, z, vx: 0, vy: 0, vz: 0, facing: 0, grounded: true };
    let worst = 0;
    for (const step of fixture.steps) {
      s = stepMovement(s, step.input, fixture.movement, world, dt);
      const [px, py, pz] = step.position;
      worst = Math.max(worst, Math.hypot(s.x - px, s.y - py, s.z - pz));
    }
    expect(worst).toBeLessThan(0.05);
  });
});
