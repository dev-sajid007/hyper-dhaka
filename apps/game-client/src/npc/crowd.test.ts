import { NullEngine, Scene } from "@babylonjs/core";
import type { EntityState, MovementConfig } from "@hyper-dhaka/game-types";
import { describe, expect, it } from "vitest";
import { npcPalette, NpcCrowd, ROLE_STUDENT, ROLE_WORSHIPPER } from "./crowd";

const movement = { capsuleRadius: 0.35, capsuleHalfHeight: 0.55 } as unknown as MovementConfig;

const npc = (id: number, x: number, z: number, role = 0): EntityState => ({
  id,
  kind: "npc",
  position: { x, y: 0, z },
  rotation: { x: 0, y: 0, z: 0, w: 1 },
  velocity: { x: 0, y: 0, z: -1.2 },
  vehicle: null,
  seat: null,
  name: null,
  npc: { look: (role << 24) | id, activity: "walking", giver: false },
});

describe("npc crowd", () => {
  it("dresses students and worshippers", () => {
    expect(npcPalette((ROLE_STUDENT << 24) | 5).pants.b).toBeGreaterThan(0.25);
    expect(npcPalette((ROLE_WORSHIPPER << 24) | 5).shirt.r).toBeGreaterThan(0.9);
    expect(npcPalette(7)).toEqual(npcPalette(7));
  });

  it("draws only the nearest NPCs within range and forgets departed ones", () => {
    const engine = new NullEngine();
    const scene = new Scene(engine);
    const crowd = new NpcCrowd(scene, { addCaster: () => {} }, movement);
    crowd.limit = 3;
    for (let i = 1; i <= 6; i++) crowd.apply(npc(i, i * 5, 0, i % 2), 0);
    crowd.apply(npc(99, 500, 0), 0);
    crowd.update(0, 0, { x: 0, z: 0 }, 0.016, () => true);
    expect(crowd.count).toBe(7);
    expect(crowd.rendered).toBe(3);
    expect(scene.transformNodes.some((t) => t.name.startsWith("npc-1"))).toBe(true);
    expect(scene.transformNodes.some((t) => t.name.startsWith("npc-6"))).toBe(false);
    // Moving the focus re-ranks after the interval.
    crowd.update(1000, 1, { x: 30, z: 0 }, 0.016, () => true);
    expect(scene.transformNodes.some((t) => t.name.startsWith("npc-6"))).toBe(true);
    expect(scene.transformNodes.some((t) => t.name.startsWith("npc-1-"))).toBe(false);
    crowd.prune(new Set([2, 3]), []);
    expect(crowd.count).toBe(2);
    expect(crowd.positions()).toHaveLength(2);
    crowd.clear();
    expect(crowd.count).toBe(0);
    engine.dispose();
  });
});
