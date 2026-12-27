// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import type { Folder, MeetingSummary, MoveReport } from "./api";
import { actOn, ALL, askFolder, COLORS, counts, freeColor, HIDDEN, inPlace, moveText, NO_PICKS, NOT_SORTED, onHomeOf, parseRules, placeName, rangePick, stillTrue, togglePick } from "./folders";

const folder = (id: string, name: string, color = "clay", claude = false): Folder => ({
  id, name, color, rules: [], claude: claude ? { config_dir: null, email: "maya@example.com", org_name: null } : null, on_home: true,
});
const meeting = (path: string, where: string): MeetingSummary => ({ path, title: path, date: null, duration: null, kind: "meeting", status: null, snippet: "", people: [], folder: where });
const two = [folder("w", "Work", "clay", true), folder("p", "Personal", "blue", true)];

describe("places", () => {
  const list = [meeting("a", "w"), meeting("b", "w"), meeting("c", "p"), meeting("d", NOT_SORTED), meeting("e", HIDDEN)];

  test("a hidden meeting counts in Hidden only", () => {
    const n = counts(list);
    expect([n.get(ALL), n.get("w"), n.get("p"), n.get(NOT_SORTED), n.get(HIDDEN)]).toEqual([4, 2, 1, 1, 1]);
    expect(counts([]).get(ALL)).toBe(0);
    expect(list.filter((m) => inPlace(m, ALL)).map((m) => m.path)).toEqual(["a", "b", "c", "d"]);
    expect(list.filter((m) => inPlace(m, HIDDEN)).map((m) => m.path)).toEqual(["e"]);
  });

  test("the home page of All meetings leaves out Hidden and the folders that are off", () => {
    const folders = [two[0], { ...two[1], on_home: false }];
    const pages = (at: string) => [ALL, "w", "p", NOT_SORTED, HIDDEN].filter((p) => onHomeOf(p, at, folders));
    expect(pages("w")).toEqual([ALL, "w"]);
    expect(pages("p")).toEqual(["p"]);
    expect(pages(NOT_SORTED)).toEqual([ALL, NOT_SORTED]);
    expect(pages(HIDDEN)).toEqual([HIDDEN]);
    expect(pages("gone")).toEqual([ALL, NOT_SORTED]);
  });

  test("a folder that is gone reads as Not sorted", () => {
    expect(["w", NOT_SORTED, HIDDEN, ALL, "gone"].map((p) => placeName(two, p))).toEqual(["Work", "Not sorted", "Hidden", "All meetings", "Not sorted"]);
  });
});

describe("colours", () => {
  test("a new folder takes a colour that is free", () => {
    expect(freeColor([])).toBe("clay");
    expect(freeColor(two)).toBe("green");
    expect(COLORS).toContain(freeColor(COLORS.map((c, i) => folder(`${i}`, c, c))) as never);
  });

  test("the backend and the stylesheet know the same colours", () => {
    const read = (p: string) => readFileSync(new URL(p, import.meta.url), "utf8");
    const rust = read("../src-tauri/src/folders.rs").match(/COLORS: &\[&str\] = &\[([^\]]+)\]/)![1];
    expect([...rust.matchAll(/"(\w+)"/g)].map((m) => m[1])).toEqual([...COLORS]);
    // Once in the light palette and once in the dark one.
    for (const c of COLORS) expect(read("./tokens.css").split(`--folder-${c}:`).length).toBe(3);
  });
});

test("rules are read from free text", () => {
  expect(parseRules(" Example.com, maya@example.org\n@example.com ;")).toEqual(["@example.com", "maya@example.org"]);
  expect(parseRules("  ")).toEqual([]);
});

describe("the message after a move", () => {
  const moved = (n: number) => Array.from({ length: n }, (_, i) => ({ path: `/w/${i}`, from_path: `/${i}`, from: "" }));
  const report = (r: Partial<MoveReport>): MoveReport => ({ moved: [], failed: [], waiting: 0, ...r });

  test("says what moved, what waits and what stayed", () => {
    expect(moveText(report({ moved: moved(1) }), "Work")).toBe("Moved to Work.");
    expect(moveText(report({ moved: moved(1) }), "Work", "Design review")).toBe("Moved “Design review” to Work.");
    expect(moveText(report({ moved: moved(3) }), "Work")).toBe("Moved 3 meetings to Work.");
    expect(moveText(report({ waiting: 1 }), "Work")).toBe("1 meeting will move to Work when Margin is done with it.");
    expect(moveText(report({ moved: moved(1), failed: [{ path: "/x", error: "In use." }, { path: "/y", error: "In use." }] }), "Work")).toBe("Moved to Work. 2 meetings stayed. In use.");
  });
});

describe("the message about a move", () => {
  const told = [{ path: "/m/Personal/a.md", from_path: "/m/Work/a.md", from: "w" }];

  test("is over when the meeting moves again, and not for its own event or another meeting", () => {
    expect(stillTrue(told, "/m/Personal/a.md", "/m/a.md")).toBe(false);
    expect(stillTrue(told, "/m/Work/a.md", "/m/Personal/a.md")).toBe(true);
    expect(stillTrue(told, "/m/Work/b.md", "/m/Hidden/b.md")).toBe(true);
  });
});

describe("the folder that Ask starts with", () => {
  test("is the one in the sidebar, then the one of the meeting, then the first with an account", () => {
    expect(askFolder(two, "p", "w")).toBe("p");
    expect(askFolder(two, ALL, "p")).toBe("p");
    expect(askFolder(two, NOT_SORTED, HIDDEN)).toBe("w");
  });

  test("is never a folder with no Claude", () => {
    const mixed = [folder("n", "Notes"), folder("w", "Work", "clay", true)];
    expect(askFolder(mixed, "n", "n")).toBe("w");
    expect(askFolder([folder("n", "Notes")], "n", "n")).toBeNull();
  });
});

describe("picking rows", () => {
  const order = ["a", "b", "c", "d"];

  test("a toggle starts with the open meeting", () => {
    const one = togglePick(NO_PICKS, "c", "a");
    expect(one.paths).toEqual(["a", "c"]);
    expect(togglePick(one, "a", "a").paths).toEqual(["c"]);
    expect(togglePick(NO_PICKS, "a", "a").paths).toEqual(["a"]);
  });

  test("a range runs from the anchor, in both directions", () => {
    const from = { paths: ["b"], anchor: "b" };
    expect(rangePick(from, order, "d", null)).toEqual({ paths: ["b", "c", "d"], anchor: "b" });
    expect(rangePick(from, order, "a", null).paths).toEqual(["a", "b"]);
    expect(rangePick(NO_PICKS, order, "c", "b").paths).toEqual(["b", "c"]);
    expect(rangePick({ paths: [], anchor: "gone" }, order, "c", null).paths).toEqual(["c"]);
  });

  test("a menu on a row outside the picks acts on that row alone", () => {
    const picks = { paths: ["a", "b"], anchor: "a" };
    expect(actOn(picks, "b")).toEqual(["a", "b"]);
    expect(actOn(picks, "d")).toEqual(["d"]);
  });
});
