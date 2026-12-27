// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import { sizeForKey, stepSize } from "./textSize";

describe("text size", () => {
  test("steps up and down and stops at the ends", () => {
    expect(stepSize(100, 1)).toBe(110);
    expect(stepSize(125, -1)).toBe(110);
    expect(stepSize(150, 1)).toBe(150);
    expect(stepSize(90, -1)).toBe(90);
    // A size that is no choice counts as 100.
    expect(stepSize(137, 1)).toBe(110);
  });

  test("reads plus, minus and 0, also with Shift", () => {
    expect(sizeForKey("=", 100)).toBe(110);
    expect(sizeForKey("+", 100)).toBe(110);
    expect(sizeForKey("-", 100)).toBe(90);
    expect(sizeForKey("_", 100)).toBe(90);
    expect(sizeForKey("0", 150)).toBe(100);
    expect(sizeForKey("9", 100)).toBeNull();
  });
});
