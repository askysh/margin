// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import type { MissingPart, Turn } from "./api";
import { missingLine, missingRows } from "./missing";

const part = (side: MissingPart["side"], from_secs: number, to_secs: number): MissingPart => ({ side, from_secs, to_secs });
const turn = (ts: string): Turn => ({ speaker: null, ts, text: "x", source: null });

describe("missingLine", () => {
  test("says nothing when nothing is missing", () => {
    expect(missingLine([])).toBeNull();
  });
  test("names your side and the times", () => {
    expect(missingLine([part("you", 41, 136)])).toBe("Your side is missing from 0:41 to 2:16.");
  });
  test("names the other side", () => {
    expect(missingLine([part("them", 70, 140)])).toBe("The other side is missing from 1:10 to 2:20.");
  });
  test("another output in place of the call may be missing", () => {
    const maybe = { ...part("them", 30, 100), maybe: true };
    expect(missingLine([part("you", 30, 100), part("them", 20, 30), maybe])).toBe("The other side is missing from 0:20 to 0:30. Your side is missing from 0:30 to 1:40. The other side may be missing from 0:30 to 1:40.");
  });
  test("a recording in person has no sides", () => {
    expect(missingLine([part("sound", 0, 3725)])).toBe("Sound is missing from 0:00 to 1:02:05.");
  });
  test("lists two or three parts", () => {
    expect(missingLine([part("you", 41, 60), part("you", 90, 100)])).toBe("Your side is missing from 0:41 to 1:00 and from 1:30 to 1:40.");
    expect(missingLine([part("you", 1, 9), part("you", 20, 30), part("you", 40, 50)])).toBe("Your side is missing from 0:01 to 0:09, from 0:20 to 0:30 and from 0:40 to 0:50.");
  });
  test("counts many parts", () => {
    const many = [0, 1, 2, 3, 4].map((i) => part("you", i * 100, i * 100 + 50));
    expect(missingLine(many)).toBe("Your side is missing in 5 places, 4:10 in all. The transcript shows where.");
  });
  test("both sides at once are one sentence", () => {
    expect(missingLine([part("you", 41, 136), part("them", 42, 135)])).toBe("Both sides are missing from 0:41 to 2:16.");
    expect(missingLine([part("you", 41, 136), part("them", 70, 136)])).toBe("Your side is missing from 0:41 to 2:16. The other side is missing from 1:10 to 2:16.");
  });
});

describe("missingRows", () => {
  const turns = [turn("0:05"), turn("0:30"), turn("1:50"), turn("2:30")];
  test("each part is before the first turn that starts in it or after it", () => {
    const rows = missingRows([part("you", 41, 100), part("you", 200, 260)], turns);
    expect([...rows.entries()]).toEqual([
      [2, ["Your side is missing from 0:41 to 1:40."]],
      [4, ["Your side is missing from 3:20 to 4:20."]],
    ]);
  });
  test("two parts before the same turn keep their order", () => {
    const rows = missingRows([part("them", 45, 60), part("you", 41, 52)], turns);
    expect(rows.get(2)).toEqual(["Your side is missing from 0:41 to 0:52.", "The other side is missing from 0:45 to 1:00."]);
  });
});
