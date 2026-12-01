// Artificial-latency test for prediction, reconciliation and interpolation.
//
// A fake authoritative server (same movement model, one input per tick,
// repeat-last when starved, like crates/game-core) is connected to a
// Predictor through a delayed, jittery, ordered link. We check that local
// prediction converges onto the server state (no persistent divergence) even
// after the server applies a correction the client could not predict.
import type { EntityState, Input, MovementConfig, WorldConfig } from "@hyper-dhaka/game-types";
import { describe, expect, it } from "vitest";
import { InterpolationBuffer, ServerClock, slerp } from "./interpolation";
import { fromServer, horizontalVelocity, stepMovement, type KinState } from "./movement";
import { Predictor } from "./prediction";

const movement: MovementConfig = {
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
const world: WorldConfig = {
  name: "test",
  groundHalfExtent: 50,
  obstacles: [{ center: { x: 0, y: 1.5, z: -10 }, halfExtents: { x: 8, y: 1.5, z: 0.5 } }],
  spawnPoints: [
    { x: -4, y: 0, z: 12 },
    { x: 4, y: 0, z: 12 },
  ],
};
const TICK_HZ = 30;
const DT = 1 / TICK_HZ;

function rest(x: number, z: number): KinState {
  return { x, y: 0, z, vx: 0, vy: 0, vz: 0, facing: 0, grounded: true };
}

describe("movement model", () => {
  it("yaw 0 forward is -Z and right is +X", () => {
    const [vx, vz] = horizontalVelocity(movement, { moveX: 0, moveZ: 1, yaw: 0, jump: false, sprint: false });
    expect(vx).toBeCloseTo(0);
    expect(vz).toBeCloseTo(-4);
    const [rx, rz] = horizontalVelocity(movement, { moveX: 1, moveZ: 0, yaw: 0, jump: false, sprint: false });
    expect(rx).toBeCloseTo(4);
    expect(rz).toBeCloseTo(0);
  });

  it("cannot walk through the wall", () => {
    let s = rest(0, -5);
    for (let i = 0; i < 150; i++) {
      s = stepMovement(s, { moveX: 0, moveZ: 1, yaw: 0, jump: false, sprint: true }, movement, world, DT);
      expect(s.z).toBeGreaterThan(-9.5);
    }
  });

  it("jumps only from the ground and lands", () => {
    let s = rest(0, 20);
    s = stepMovement(s, { moveX: 0, moveZ: 0, yaw: 0, jump: true, sprint: false }, movement, world, DT);
    expect(s.grounded).toBe(false);
    const vy = s.vy;
    s = stepMovement(s, { moveX: 0, moveZ: 0, yaw: 0, jump: true, sprint: false }, movement, world, DT);
    expect(s.vy).toBeLessThan(vy);
    for (let i = 0; i < 60; i++) s = stepMovement(s, { moveX: 0, moveZ: 0, yaw: 0, jump: false, sprint: false }, movement, world, DT);
    expect(s.grounded).toBe(true);
    expect(s.y).toBe(0);
  });
});

interface Packet<T> {
  at: number;
  data: T;
}

/** Ordered link with fixed lag and random jitter (deterministic PRNG). */
class Link<T> {
  private q: Packet<T>[] = [];
  private last = 0;
  private seed = 12345;
  constructor(
    private lag: number,
    private jitter: number,
  ) {}
  private rand(): number {
    this.seed = (this.seed * 1103515245 + 12345) & 0x7fffffff;
    return this.seed / 0x7fffffff;
  }
  send(now: number, data: T): void {
    const at = Math.max(this.last, now + this.lag + this.rand() * this.jitter);
    this.last = at;
    this.q.push({ at, data });
  }
  receive(now: number): T[] {
    const out: T[] = [];
    while (this.q.length && this.q[0]!.at <= now) out.push(this.q.shift()!.data);
    return out;
  }
}

class FakeServer {
  state: KinState = rest(4, 12);
  pending: Input[] = [];
  last: Input = { seq: 0, moveX: 0, moveZ: 0, yaw: 0, jump: false, sprint: false, interact: false, talk: false };
  ack = 0;
  tick = 0;
  push(i: Input) {
    if (i.seq > this.ack && !this.pending.some((p) => p.seq >= i.seq)) this.pending.push(i);
  }
  step() {
    const steps = this.pending.length > 2 ? 2 : 1;
    for (let k = 0; k < steps; k++) {
      const next = this.pending.shift();
      let input: Input;
      if (next) {
        this.ack = next.seq;
        this.last = next;
        input = next;
      } else {
        input = { ...this.last, jump: false };
      }
      this.state = stepMovement(this.state, input, movement, world, DT);
    }
    this.tick++;
  }
  entity(): EntityState {
    const s = this.state;
    return {
      id: 1,
      kind: "player",
      position: { x: s.x, y: s.y, z: s.z },
      rotation: { x: 0, y: Math.sin(s.facing / 2), z: 0, w: Math.cos(s.facing / 2) },
      velocity: { x: s.vx, y: s.vy, z: s.vz },
    };
  }
}

function scriptedInput(seq: number): Omit<Input, "seq"> {
  const t = seq * DT;
  const base = { interact: false, talk: false };
  if (t < 1.5) return { ...base, moveX: 0, moveZ: 1, yaw: 0, jump: false, sprint: false };
  if (t < 3) return { ...base, moveX: 1, moveZ: 1, yaw: 0.8, jump: seq % 20 === 0, sprint: true };
  if (t < 5) return { ...base, moveX: 0, moveZ: 1, yaw: Math.PI, jump: false, sprint: false };
  return { ...base, moveX: 0, moveZ: 0, yaw: Math.PI, jump: false, sprint: false };
}

function runScenario(lagMs: number, jitterMs: number, perturbAtTick: number | null) {
  const server = new FakeServer();
  const up = new Link<Input>(lagMs, jitterMs);
  const down = new Link<{ ack: number; e: EntityState }>(lagMs, jitterMs);
  const predictor = new Predictor(
    fromServer(server.entity().position, server.entity().velocity, 0, movement, world),
    movement,
    world,
    DT,
  );
  let seq = 0;
  let maxCorrectionWhileMoving = 0;
  const durationMs = 8000;
  let serverAcc = 0;
  let snapAcc = 0;
  let clientAcc = 0;
  let renderErr = Infinity;
  for (let now = 0; now <= durationMs; now += 1) {
    // Client fixed step.
    clientAcc += 1;
    if (clientAcc >= 1000 / TICK_HZ && seq < 5.5 * TICK_HZ) {
      clientAcc -= 1000 / TICK_HZ;
      seq++;
      const input: Input = { seq, ...scriptedInput(seq) };
      predictor.applyLocal(input);
      up.send(now, input);
    }
    // Server.
    for (const i of up.receive(now)) server.push(i);
    serverAcc += 1;
    if (serverAcc >= 1000 / TICK_HZ) {
      serverAcc -= 1000 / TICK_HZ;
      server.step();
      if (perturbAtTick !== null && server.tick === perturbAtTick) server.state = { ...server.state, x: server.state.x + 0.6 };
    }
    snapAcc += 1;
    if (snapAcc >= 50) {
      snapAcc -= 50;
      down.send(now, { ack: server.ack, e: server.entity() });
    }
    for (const s of down.receive(now)) {
      predictor.reconcile(s.e, s.ack);
      if (now < 5000 && perturbAtTick === null) maxCorrectionWhileMoving = Math.max(maxCorrectionWhileMoving, predictor.lastCorrection);
    }
    const p = predictor.renderPosition(1, 0.001);
    renderErr = Math.hypot(p.x - server.state.x, p.y - server.state.y, p.z - server.state.z);
  }
  return { predictor, server, maxCorrectionWhileMoving, renderErr };
}

describe("prediction and reconciliation under artificial latency", () => {
  it("tracks the server closely while moving with 150 ms lag + 40 ms jitter", () => {
    const r = runScenario(150, 40, null);
    // Jitter causes starved server ticks (repeat-last), so small corrections are expected.
    expect(r.maxCorrectionWhileMoving).toBeLessThan(0.6);
    expect(r.predictor.pendingCount).toBe(0);
    expect(r.predictor.divergenceFrom(r.server.state)).toBeLessThan(1e-6);
    expect(r.renderErr).toBeLessThan(0.01);
  });

  it("converges after an unpredictable server correction", () => {
    const r = runScenario(200, 60, 60);
    expect(r.predictor.divergenceFrom(r.server.state)).toBeLessThan(1e-6);
    expect(r.renderErr).toBeLessThan(0.01);
  });

  it("works with no latency", () => {
    const r = runScenario(0, 0, null);
    expect(r.predictor.divergenceFrom(r.server.state)).toBeLessThan(1e-6);
  });
});

describe("remote interpolation", () => {
  const e = (x: number, yaw: number): EntityState => ({
    id: 2,
    kind: "player",
    position: { x, y: 0, z: 0 },
    rotation: { x: 0, y: Math.sin(yaw / 2), z: 0, w: Math.cos(yaw / 2) },
    velocity: { x: 10, y: 0, z: 0 },
  });

  it("interpolates between samples and clamps extrapolation", () => {
    const b = new InterpolationBuffer();
    b.push(0, e(0, 0));
    b.push(100, e(1, 1));
    b.push(100, e(5, 0)); // duplicate time ignored
    expect(b.sample(50)!.position.x).toBeCloseTo(0.5);
    expect(b.sample(-10)!.position.x).toBe(0);
    // 100 ms past the last sample at 10 m/s, capped at 100 ms of extrapolation.
    expect(b.sample(500)!.position.x).toBeCloseTo(2);
  });

  it("slerp is normalised and takes the short path", () => {
    const a = { x: 0, y: 0, z: 0, w: 1 };
    const b = { x: 0, y: -Math.sin(0.5), z: 0, w: -Math.cos(0.5) }; // same rotation as +1 rad, negated
    const q = slerp(a, b, 0.5);
    expect(Math.hypot(q.x, q.y, q.z, q.w)).toBeCloseTo(1);
    expect(2 * Math.atan2(q.y, q.w)).toBeCloseTo(0.5);
  });

  it("server clock tracks the fastest arrival", () => {
    const c = new ServerClock();
    c.observe(1000, 500); // offset 500
    c.observe(1050, 600); // slower packet, offset sample 450
    expect(c.now(1000)).toBeGreaterThan(1495);
    c.observe(1100, 590); // faster, offset 510
    expect(c.now(1000)).toBeCloseTo(1510);
  });
});
