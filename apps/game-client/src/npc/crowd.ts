// Pedestrians from snapshots. Every NPC is interpolated (they are solid for
// prediction), but only the nearest few — the graphics preset decides how
// many — get a full animated character, to bound draw calls.
import { Color3, Quaternion, type Scene } from "@babylonjs/core";
import type { EntityState, MovementConfig, Vec3 } from "@hyper-dhaka/game-types";
import { Animator, MotionTracker } from "../player/animator";
import { Humanoid, paletteFor, type CasterSink, type Palette } from "../player/humanoid";
import { InterpolationBuffer } from "../player/interpolation";
import { yawOfQuat } from "../player/movement";

/** Role codes packed in the top byte of `NpcInfo.look` (game-npc `Role::code`). */
export const ROLE_STUDENT = 1;
export const ROLE_WORSHIPPER = 3;
const MAX_DISTANCE = 75;
const RERANK_MS = 400;

/** Outfit from the appearance seed: school uniforms, white panjabi for the mosque. */
export function npcPalette(look: number): Palette {
  const base = paletteFor(look & 0x00ffffff);
  const role = look >>> 24;
  if (role === ROLE_STUDENT) {
    return { ...base, shirt: new Color3(0.93, 0.93, 0.9), pants: new Color3(0.1, 0.14, 0.3) };
  }
  if (role === ROLE_WORSHIPPER) {
    return { ...base, shirt: new Color3(0.95, 0.95, 0.92), pants: new Color3(0.88, 0.88, 0.85) };
  }
  return base;
}

interface Npc {
  buffer: InterpolationBuffer;
  look: number;
  latest: EntityState;
  avatar: Humanoid | null;
  animator: Animator;
  tracker: MotionTracker;
}

export class NpcCrowd {
  private readonly npcs = new Map<number, Npc>();
  private rankedAt = -Infinity;
  private readonly q = new Quaternion();
  limit = 24;

  constructor(
    private readonly scene: Scene,
    private readonly shadows: CasterSink,
    private readonly movement: MovementConfig,
  ) {}

  apply(e: EntityState, serverMs: number): void {
    let n = this.npcs.get(e.id);
    if (!n) {
      n = {
        buffer: new InterpolationBuffer(),
        look: e.npc?.look ?? e.id,
        latest: e,
        avatar: null,
        animator: new Animator(),
        tracker: new MotionTracker(),
      };
      this.npcs.set(e.id, n);
      this.rankedAt = -Infinity;
    }
    n.latest = e;
    n.buffer.push(serverMs, e);
  }

  /** Forget NPCs that went inside or out of range. */
  prune(present: Set<number>, removed: number[]): void {
    for (const [id, n] of this.npcs) {
      if (!present.has(id) || removed.includes(id)) {
        n.avatar?.dispose();
        this.npcs.delete(id);
      }
    }
  }

  /** Latest authoritative positions (solid for local prediction). */
  positions(): Vec3[] {
    return [...this.npcs.values()].map((n) => n.latest.position);
  }

  get count(): number {
    return this.npcs.size;
  }

  get rendered(): number {
    let k = 0;
    for (const n of this.npcs.values()) if (n.avatar) k += 1;
    return k;
  }

  /** Give characters to the nearest `limit` NPCs within range of `focus`. */
  private rank(focus: { x: number; z: number }): void {
    const ranked = [...this.npcs.entries()]
      .map(([id, n]) => ({ id, n, d: Math.hypot(n.latest.position.x - focus.x, n.latest.position.z - focus.z) }))
      .sort((a, b) => a.d - b.d || a.id - b.id);
    ranked.forEach(({ id, n, d }, i) => {
      const want = i < this.limit && d <= MAX_DISTANCE;
      if (want && !n.avatar) {
        n.avatar = new Humanoid(this.scene, this.shadows, `npc-${id}`, this.movement, npcPalette(n.look));
        n.animator = new Animator();
        n.tracker = new MotionTracker();
      } else if (!want && n.avatar) {
        n.avatar.dispose();
        n.avatar = null;
      }
    });
  }

  update(
    nowMs: number,
    sampleAt: number | null,
    focus: { x: number; z: number },
    frameDt: number,
    grounded: (p: Vec3, vy: number) => boolean,
  ): void {
    if (nowMs - this.rankedAt > RERANK_MS) {
      this.rankedAt = nowMs;
      this.rank(focus);
    }
    if (sampleAt === null) return;
    for (const n of this.npcs.values()) {
      if (!n.avatar) continue;
      const s = n.buffer.sample(sampleAt);
      if (!s) continue;
      n.avatar.root.position.set(s.position.x, s.position.y, s.position.z);
      const facing = yawOfQuat(s.rotation);
      Quaternion.RotationYawPitchRollToRef(facing, 0, 0, this.q);
      n.avatar.root.rotationQuaternion?.copyFrom(this.q);
      const sig = n.tracker.update(s.position, facing, frameDt);
      n.avatar.apply(n.animator.update({ ...sig, grounded: grounded(s.position, sig.vy) }, frameDt));
    }
  }

  has(id: number): boolean {
    return this.npcs.has(id);
  }

  /** Mission givers (from the latest snapshot). */
  givers(): { id: number; name: string; x: number; z: number }[] {
    const out = [];
    for (const [id, n] of this.npcs) {
      if (n.latest.npc?.giver && n.latest.name) out.push({ id, name: n.latest.name, x: n.latest.position.x, z: n.latest.position.z });
    }
    return out;
  }

  /** Named NPCs drawn as characters, at their interpolated positions (for nameplates). */
  named(sampleAt: number): { id: number; name: string; pos: Vec3 }[] {
    const out = [];
    for (const [id, n] of this.npcs) {
      if (!n.avatar || !n.latest.name) continue;
      const s = n.buffer.sample(sampleAt);
      if (s) out.push({ id, name: n.latest.name, pos: s.position });
    }
    return out;
  }

  clear(): void {
    for (const n of this.npcs.values()) n.avatar?.dispose();
    this.npcs.clear();
  }
}
