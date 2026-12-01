import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { Vector3 } from "@babylonjs/core";
import type { MapManifest, MovementConfig } from "@hyper-dhaka/game-types";
import { describe, expect, it } from "vitest";
import { CollisionBlocker, rayPrism } from "../player/camera";
import { floorHeight, polygonQuery, stepMovement, toCollisionPrism, type CollisionWorld, type KinState } from "../player/movement";
import { chunkDistance, ManifestError, resolveMapUrl, validateManifest } from "./mapStream";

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

// L-shaped 4 m building and a 0.25 m island (same shapes as the Rust physics test).
const building = toCollisionPrism({
  footprint: [
    [0, 20],
    [6, 20],
    [6, 22],
    [2, 22],
    [2, 26],
    [0, 26],
  ],
  base: 0,
  top: 4,
});
const island = toCollisionPrism({
  footprint: [
    [-10, 20],
    [-6, 20],
    [-6, 24],
    [-10, 24],
  ],
  base: 0,
  top: 0.25,
});
const world: CollisionWorld = { groundHalfExtent: 50, obstacles: [], prisms: [building, island] };
const at = (x: number, z: number): KinState => ({ x, y: 0, z, vx: 0, vy: 0, vz: 0, facing: 0, grounded: true });

describe("prism collision", () => {
  it("polygon queries handle concave shapes", () => {
    expect(polygonQuery(building.footprint, 1, 23).inside).toBe(true);
    expect(polygonQuery(building.footprint, 4, 24.5).inside).toBe(false); // the notch
    const h = polygonQuery(building.footprint, -1, 23);
    expect(h.d).toBeCloseTo(1, 9);
    expect([h.qx, h.qz]).toEqual([0, 23]);
  });

  it("blocks walking into a building", () => {
    let s = at(-3, 23);
    for (let i = 0; i < 60; i++) s = stepMovement(s, { moveX: 1, moveZ: 0, yaw: 0, jump: false, sprint: false }, cfg, world, 1 / 30);
    expect(s.x).toBeLessThan(-0.36);
    expect(s.x).toBeGreaterThan(-0.38);
  });

  it("slides into the concave notch but not through its walls", () => {
    let s = at(4, 28);
    for (let i = 0; i < 60; i++) s = stepMovement(s, { moveX: 0, moveZ: 1, yaw: 0, jump: false, sprint: false }, cfg, world, 1 / 30);
    // Walking −Z up the notch stops at its back wall (z = 22).
    expect(s.z).toBeGreaterThan(22.36);
    expect(s.z).toBeLessThan(22.38);
  });

  it("steps onto the island and treats it as floor", () => {
    let s = at(-4, 22);
    for (let i = 0; i < 30; i++) s = stepMovement(s, { moveX: -1, moveZ: 0, yaw: 0, jump: false, sprint: false }, cfg, world, 1 / 30);
    expect(s.y).toBeCloseTo(0.25, 9);
    expect(floorHeight(world, -8, 22, 0.37, 1)).toBe(0.25);
    expect(floorHeight(world, 1, 23, 0.37, 1)).toBe(0); // the building is not walkable from the street
  });
});

describe("camera rays against prisms", () => {
  it("hits walls and roofs at the right distance", () => {
    expect(rayPrism({ x: -5, y: 1, z: 23 }, { x: 1, y: 0, z: 0 }, building, 20)).toBeCloseTo(5, 9);
    const down = rayPrism({ x: 1, y: 10, z: 23 }, { x: 0, y: -1, z: 0 }, building, 20);
    expect(down).toBeCloseTo(6, 9);
    expect(rayPrism({ x: -5, y: 5, z: 23 }, { x: 1, y: 0, z: 0 }, building, 20)).toBeNull(); // above the roof
    expect(rayPrism({ x: 4, y: 1, z: 30 }, { x: 0, y: 0, z: -1 }, building, 20)).toBeCloseTo(8, 9); // into the notch
  });

  it("collision blocker returns the nearest of ground and prisms", () => {
    const b = new CollisionBlocker(() => world);
    expect(b.hit(new Vector3(-5, 1.5, 23), new Vector3(1, 0, 0), 9)).toBeCloseTo(5, 9);
    const t = b.hit(new Vector3(20, 2, 0), new Vector3(0, -1, 0).normalize(), 9);
    expect(t).toBeCloseTo(2, 9);
    expect(b.hit(new Vector3(20, 2, 0), new Vector3(1, 0, 0), 9)).toBeNull();
  });
});

describe("manifest validation", () => {
  const manifestPath = fileURLToPath(new URL("../../../../assets/maps/mirpur10/build/manifest.json", import.meta.url));
  const real = JSON.parse(readFileSync(manifestPath, "utf8")) as MapManifest;

  it("accepts the generated manifest", () => {
    const m = validateManifest(real);
    expect(m.chunks.length).toBe(16);
    expect(m.attribution).toContain("OpenStreetMap");
  });

  it("rejects bad versions, unsafe names and malformed checksums", () => {
    expect(() => validateManifest({ ...real, formatVersion: 2 })).toThrow(ManifestError);
    const bad = (patch: object) => ({ ...real, chunks: [{ ...real.chunks[0], ...patch }] });
    expect(() => validateManifest(bad({ render: "../secret.glb" }))).toThrow(ManifestError);
    expect(() => validateManifest(bad({ collision: "https://evil.example/x.json" }))).toThrow(ManifestError);
    expect(() => validateManifest(bad({ renderSha256: "abc" }))).toThrow(ManifestError);
    expect(() => validateManifest(null)).toThrow(ManifestError);
  });

  it("refuses manifests on another origin", () => {
    expect(resolveMapUrl("http://localhost:8080", { manifestUrl: "/maps/x/manifest.json", attribution: "" }).href).toBe(
      "http://localhost:8080/maps/x/manifest.json",
    );
    expect(() => resolveMapUrl("http://localhost:8080", { manifestUrl: "https://evil.example/m.json", attribution: "" })).toThrow(
      ManifestError,
    );
  });

  it("measures distance to chunk squares", () => {
    expect(chunkDistance({ x: 0, z: 0 }, 128, 10, 10)).toBe(0);
    expect(chunkDistance({ x: 1, z: 0 }, 128, 100, 10)).toBe(28);
    expect(chunkDistance({ x: -1, z: -1 }, 128, 3, 4)).toBe(5);
  });
});
