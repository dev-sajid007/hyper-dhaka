// Replays the server's Mirpur-10 trajectory (crates/game-player/tests/
// parity_map.rs) through client prediction with the same collision chunks.
// Each step starts from the server's previous state (as reconciliation
// does), so errors are per-step disagreements, not accumulated drift.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { ChunkCollision, MapManifest, MovementConfig, Obstacle } from "@hyper-dhaka/game-types";
import { describe, expect, it } from "vitest";
import { stepMovement, toCollisionPrism, type CollisionWorld, type KinState, type MoveInput } from "./movement";

interface Step {
  input: MoveInput & { seq: number };
  position: [number, number, number];
  velocity: [number, number, number];
  facing: number;
  grounded: boolean;
}

const root = new URL("../../../../", import.meta.url);
const read = (rel: string) => readFileSync(fileURLToPath(new URL(rel, root)), "utf8");
const fixture = JSON.parse(read("crates/game-player/fixtures/parity_mirpur10.json")) as {
  tickRate: number;
  movement: MovementConfig;
  groundHalfExtent: number;
  obstacles: Obstacle[];
  start: [number, number, number];
  steps: Step[];
};
const buildDir = "assets/maps/mirpur10/build/";
const manifest = JSON.parse(read(`${buildDir}manifest.json`)) as MapManifest;
const prisms = manifest.chunks.flatMap(
  (c) => (JSON.parse(read(`${buildDir}${c.collision}`)) as ChunkCollision).prisms.map(toCollisionPrism),
);
const world: CollisionWorld = { groundHalfExtent: fixture.groundHalfExtent, obstacles: fixture.obstacles, prisms };

function replayErrors(): number[] {
  const dt = 1 / fixture.tickRate;
  const [x, y, z] = fixture.start;
  let s: KinState = { x, y, z, vx: 0, vy: 0, vz: 0, facing: 0, grounded: true };
  const errors: number[] = [];
  for (const step of fixture.steps) {
    const next = stepMovement(s, step.input, fixture.movement, world, dt);
    const [px, py, pz] = step.position;
    errors.push(Math.hypot(next.x - px, next.y - py, next.z - pz));
    s = {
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
  return errors;
}

describe("client prediction on the Mirpur-10 map", () => {
  it("agrees with the server step by step", () => {
    const errors = replayErrors().sort((a, b) => a - b);
    const q = (f: number) => errors[Math.min(errors.length - 1, Math.floor(f * errors.length))]!;
    console.log(
      `steps ${errors.length} p50 ${q(0.5).toFixed(4)} p95 ${q(0.95).toFixed(4)} p99 ${q(0.99).toFixed(4)} max ${errors[errors.length - 1]!.toFixed(4)} >2cm ${errors.filter((e) => e > 0.02).length}`,
    );
    expect(errors.length).toBe(fixture.steps.length);
    // Measured 2026-12-01: p50 0, p95 2.6 cm, p99 3.6 cm, max 13 cm (wall
    // corners, where Rapier's sweep and the analytic push-out differ).
    // Thresholds leave headroom but catch any real divergence.
    expect(q(0.5)).toBeLessThan(0.005);
    expect(q(0.95)).toBeLessThan(0.04);
    expect(q(0.99)).toBeLessThan(0.06);
    expect(errors[errors.length - 1]!).toBeLessThan(0.25);
  });
});
