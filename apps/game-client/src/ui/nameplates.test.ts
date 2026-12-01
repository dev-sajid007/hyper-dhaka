import { describe, expect, it } from "vitest";
import { plateOpacity } from "./nameplates";

describe("nameplate fading", () => {
  it("is fully visible up close, fades out, then hides", () => {
    expect(plateOpacity(3)).toBe(1);
    expect(plateOpacity(28)).toBe(1);
    expect(plateOpacity(35)).toBeCloseTo(0.5);
    expect(plateOpacity(42)).toBeCloseTo(0);
    expect(plateOpacity(60)).toBe(0);
    expect(plateOpacity(Number.NaN)).toBe(0);
  });
});
