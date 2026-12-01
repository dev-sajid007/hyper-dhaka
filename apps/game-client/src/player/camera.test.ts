import { Vector3 } from "@babylonjs/core";
import { describe, expect, it } from "vitest";
import { COLLISION_PADDING, MIN_BOOM, boomDirection, nextBoomLength } from "./camera";

describe("camera boom", () => {
  it("snaps in immediately when blocked", () => {
    expect(nextBoomLength(5, 5, 2, 1 / 60)).toBeCloseTo(2 - COLLISION_PADDING, 6);
  });

  it("never collapses below the minimum boom", () => {
    expect(nextBoomLength(5, 5, 0.1, 1 / 60)).toBe(MIN_BOOM);
  });

  it("eases back out when the obstruction clears", () => {
    let boom = 1.5;
    const first = nextBoomLength(boom, 5, null, 1 / 60);
    expect(first).toBeGreaterThan(boom);
    expect(first).toBeLessThan(2); // no pop
    for (let i = 0; i < 180; i++) boom = nextBoomLength(boom, 5, null, 1 / 60);
    expect(boom).toBeCloseTo(5, 2);
  });

  it("stays put when clear at the desired distance", () => {
    expect(nextBoomLength(5, 5, null, 1 / 60)).toBeCloseTo(5, 9);
    expect(nextBoomLength(5, 5, 7, 1 / 60)).toBeCloseTo(5, 9);
  });

  it("sits behind the camera's look direction", () => {
    // Yaw 0 looks along −Z, so the camera is behind at +Z.
    const d = boomDirection(0, 0);
    expect(d.z).toBeCloseTo(1);
    expect(d.x).toBeCloseTo(0);
    const up = boomDirection(Math.PI / 2, 0.5);
    expect(up.x).toBeCloseTo(Math.cos(0.5));
    expect(up.y).toBeCloseTo(Math.sin(0.5));
    expect(up.length()).toBeCloseTo(1);
    expect(Vector3.Dot(d, new Vector3(0, 0, -1))).toBeLessThan(0);
  });
});
