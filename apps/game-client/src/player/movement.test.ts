// Client movement rules for M02: acceleration, facing, steps and ledges.
// Geometry matches the server's test map (crates/game-world).
import type { MovementConfig, Obstacle, WorldConfig } from "@hyper-dhaka/game-types";
import { describe, expect, it } from "vitest";
import { facingOf, stepMovement, turnTowards, yawOfQuat, type KinState, type MoveInput } from "./movement";

const cfg: MovementConfig = {
  walkSpeed: 4,
  sprintSpeed: 7,
  groundAcceleration: 30,
  groundDeceleration: 40,
  airAcceleration: 6,
  turnSpeed: 10,
  stepHeight: 0.3,
  jumpSpeed: 6,
  gravity: 20,
  maxFallSpeed: 30,
  capsuleRadius: 0.35,
  capsuleHalfHeight: 0.55,
  controllerOffset: 0.02,
};
const box = (cx: number, cy: number, cz: number, hx: number, hy: number, hz: number): Obstacle => ({
  center: { x: cx, y: cy, z: cz },
  halfExtents: { x: hx, y: hy, z: hz },
});
const world: WorldConfig = {
  name: "test",
  groundHalfExtent: 50,
  obstacles: [
    box(-25, 0.1, 35, 8, 0.1, 3), // curb
    box(-25, 0.4, -40, 4, 0.4, 1), // planter
    box(27, 0.125, 30, 1, 0.125, 3), // stairs
    box(29, 0.25, 30, 1, 0.25, 3),
    box(31, 0.375, 30, 1, 0.375, 3),
    box(35, 0.375, 30, 3, 0.375, 3),
  ],
  spawnPoints: [],
};
const DT = 1 / 30;
const idle: MoveInput = { moveX: 0, moveZ: 0, yaw: 0, jump: false, sprint: false };
const east: MoveInput = { ...idle, moveX: 1 };

function at(x: number, z: number, y = 0): KinState {
  return { x, y, z, vx: 0, vy: 0, vz: 0, facing: 0, grounded: true };
}

function run(s: KinState, input: MoveInput, ticks: number, each?: (s: KinState) => void): KinState {
  for (let i = 0; i < ticks; i++) {
    s = stepMovement(s, input, cfg, world, DT);
    each?.(s);
  }
  return s;
}

describe("acceleration and facing", () => {
  it("ramps up to walk speed and back down", () => {
    let s = run(at(0, 0), { ...idle, moveZ: 1 }, 1);
    expect(Math.hypot(s.vx, s.vz)).toBeCloseTo(1, 5);
    s = run(s, { ...idle, moveZ: 1 }, 10);
    expect(Math.hypot(s.vx, s.vz)).toBeCloseTo(4, 5);
    s = run(s, idle, 4);
    expect(Math.hypot(s.vx, s.vz)).toBeLessThan(1e-9);
  });

  it("turns towards movement at the capped rate and keeps facing when idle", () => {
    let s = run(at(0, 0), east, 1);
    expect(s.facing).toBeCloseTo(-10 / 30, 5);
    s = run(s, east, 10);
    expect(s.facing).toBeCloseTo(-Math.PI / 2, 5);
    s = run(s, { ...idle, yaw: 2 }, 5);
    expect(s.facing).toBeCloseTo(-Math.PI / 2, 5);
  });

  it("angle helpers take the short arc", () => {
    expect(turnTowards(3, -3, 0.1)).toBeCloseTo(3.1, 6);
    expect(facingOf(-1, 0)).toBeCloseTo(Math.PI / 2, 6);
    expect(yawOfQuat({ y: Math.sin(-1), w: Math.cos(-1) })).toBeCloseTo(-2, 6);
  });
});

describe("steps and ledges", () => {
  it("steps up the 0.2 m curb without slowing down", () => {
    const s = run(at(-36, 35), east, 60);
    expect(s.x).toBeGreaterThan(-32);
    expect(s.y).toBeCloseTo(0.2, 6);
    expect(s.grounded).toBe(true);
  });

  it("climbs the staircase to the 0.75 m platform", () => {
    const s = run(at(23, 30), east, 60);
    expect(s.x).toBeGreaterThan(30.5);
    expect(s.y).toBeCloseTo(0.75, 6);
  });

  it("is blocked by the 0.8 m planter but can jump onto it", () => {
    let s = run(at(-32, -40), east, 60);
    expect(s.x).toBeLessThan(-29);
    expect(s.y).toBe(0);
    // Jump from contact while holding forward: limited air control carries it over the edge.
    s = run(s, { ...east, jump: true }, 1);
    s = run(s, east, 40);
    expect(s.x).toBeGreaterThan(-29);
    expect(s.y).toBeCloseTo(0.8, 6);
  });

  it("walks down steps without leaving the ground", () => {
    let airborne = 0;
    const s = run(at(36, 30, 0.75), { ...east, moveX: -1 }, 90, (st) => {
      if (!st.grounded) airborne++;
    });
    expect(s.y).toBe(0);
    expect(airborne).toBe(0);
  });
});

describe("other players", () => {
  it("are solid and slide aside", () => {
    const w = { ...world, players: [{ x: 0, y: 0, z: -3 }] };
    let s = at(0.1, 0);
    for (let i = 0; i < 60; i++) s = stepMovement(s, { ...idle, moveZ: 1 }, cfg, w, DT);
    // Walking −Z into a player 3 m ahead: we end up beside or behind it, never inside.
    expect(Math.hypot(s.x - 0, s.z + 3)).toBeGreaterThanOrEqual(2 * cfg.capsuleRadius + cfg.controllerOffset - 1e-9);
  });

  it("are ignored when far above or below", () => {
    const w = { ...world, players: [{ x: 0, y: 5, z: -1 }] };
    const s = stepMovement(at(0, -0.5), { ...idle, moveZ: 1 }, cfg, w, DT);
    expect(s.z).toBeLessThan(-0.5);
  });
});
