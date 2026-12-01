import { describe, expect, it } from "vitest";
import { clampToScreen, formatDistance } from "./marker";

describe("mission marker", () => {
  it("formats distances", () => {
    expect(formatDistance(42.4)).toBe("42 m");
    expect(formatDistance(1530)).toBe("1.5 km");
  });

  it("keeps the label on screen and flags edges", () => {
    expect(clampToScreen(400, 300, false, 800, 600)).toEqual({ x: 400, y: 300, edge: false });
    expect(clampToScreen(-50, 300, false, 800, 600)).toEqual({ x: 40, y: 300, edge: true });
    // Behind the camera: mirrored and pinned to the bottom edge.
    const b = clampToScreen(100, 200, true, 800, 600);
    expect(b).toEqual({ x: 700, y: 560, edge: true });
  });
});
