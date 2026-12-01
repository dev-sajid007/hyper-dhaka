import { describe, expect, it } from "vitest";
import { Animator, MotionTracker, type AnimSignals } from "./animator";

const DT = 1 / 60;
const still: AnimSignals = { speed: 0, vy: 0, grounded: true, turnRate: 0, accel: 0 };

function runFor(a: Animator, sig: AnimSignals, seconds: number) {
  let pose = a.update(sig, DT);
  for (let t = DT; t < seconds; t += DT) pose = a.update(sig, DT);
  return pose;
}

describe("animator states", () => {
  it("idles, walks and runs by speed", () => {
    const a = new Animator();
    runFor(a, still, 0.5);
    expect(a.state).toBe("idle");
    runFor(a, { ...still, speed: 4 }, 0.5);
    expect(a.state).toBe("walk");
    runFor(a, { ...still, speed: 7 }, 0.5);
    expect(a.state).toBe("run");
  });

  it("jumps, falls and lands", () => {
    const a = new Animator();
    runFor(a, still, 0.2);
    a.update({ ...still, grounded: false, vy: 5 }, DT);
    expect(a.state).toBe("jump");
    a.update({ ...still, grounded: false, vy: -6 }, DT);
    expect(a.state).toBe("fall");
    const landing = a.update(still, DT);
    expect(a.state).toBe("land");
    // The landing dip pushes the hips down shortly after touchdown.
    const dip = runFor(a, still, 0.1);
    expect(dip.hipOffset).toBeLessThan(-0.05);
    expect(landing.legL.lower).toBeGreaterThanOrEqual(0);
    runFor(a, still, 0.4);
    expect(a.state).toBe("idle");
  });
});

describe("gait", () => {
  it("advances one cycle per stride length travelled", () => {
    const a = new Animator();
    runFor(a, { ...still, speed: 4 }, 1); // settle blend weights
    const p0 = a.phase;
    // 1.5 m at walking pace = one full cycle.
    const steps = Math.round(1.5 / 4 / DT);
    for (let i = 0; i < steps; i++) a.update({ ...still, speed: 4 }, DT);
    const travelled = (a.phase - p0 + 2 * Math.PI) % (2 * Math.PI);
    expect(Math.min(travelled, 2 * Math.PI - travelled)).toBeLessThan(0.2);
  });

  it("swings legs in opposition and arms against legs", () => {
    const a = new Animator();
    let maxSwing = 0;
    for (let i = 0; i < 120; i++) {
      const p = a.update({ ...still, speed: 4 }, DT);
      expect(p.legL.upper).toBeCloseTo(-p.legR.upper, 6);
      expect(Math.sign(p.armL.upper) * Math.sign(p.legL.upper)).toBeLessThanOrEqual(0);
      expect(p.legL.lower).toBeGreaterThanOrEqual(0);
      expect(p.legR.lower).toBeGreaterThanOrEqual(0);
      maxSwing = Math.max(maxSwing, Math.abs(p.legL.upper));
    }
    expect(maxSwing).toBeGreaterThan(0.3);
  });

  it("does not advance the gait while airborne and banks left on a left turn", () => {
    const a = new Animator();
    runFor(a, { ...still, speed: 4 }, 0.5);
    const p0 = a.phase;
    a.update({ ...still, speed: 4, grounded: false, vy: 3 }, DT);
    expect(a.phase).toBe(p0);
    const pose = runFor(a, { ...still, speed: 4, turnRate: 3 }, 1);
    expect(pose.bank).toBeGreaterThan(0.1);
  });
});

describe("motion tracker", () => {
  it("estimates speed, vertical speed and turn rate from samples", () => {
    const t = new MotionTracker();
    let sig = t.update({ x: 0, y: 0, z: 0 }, 0, DT);
    for (let i = 1; i <= 120; i++) {
      sig = t.update({ x: (4 * i) / 60, y: (1 * i) / 60, z: 0 }, 0.5 * (i / 60), DT);
    }
    expect(sig.speed).toBeCloseTo(4, 1);
    expect(sig.vy).toBeCloseTo(1, 1);
    expect(sig.turnRate).toBeCloseTo(0.5, 1);
  });
});
