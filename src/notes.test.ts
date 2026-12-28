// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import { loadedNotes, sameNotes, storedNotes } from "./notes";

describe("storedNotes", () => {
  test("trims and rewrites level-2 headings as splice_notes does", () => {
    expect(storedNotes("\n- a\n## Big\n\n")).toBe("- a\n### Big");
    expect(storedNotes("### Keep\n#### Keep")).toBe("### Keep\n#### Keep");
    expect(storedNotes("a\r\nb")).toBe("a\nb");
  });

  test("changes a level-2 heading inside a code fence too", () => {
    expect(storedNotes("```\n## Plan\ncode\n```")).toBe("```\n### Plan\ncode\n```");
    expect(storedNotes("- a\n```")).toBe("- a\n```");
    expect(storedNotes("~~~\n## Transcript")).toBe("~~~\n### Transcript");
    expect(storedNotes("- a\n  ```\n  ## not at column 0")).toBe("- a\n  ```\n  ## not at column 0");
  });

  test("handles CRLF lines, also inside a fence", () => {
    expect(storedNotes("```\r\n## Plan\r\nx\r\n```\r\n")).toBe("```\n### Plan\nx\n```");
    expect(storedNotes("a\r\n\r\nb\r\n")).toBe("a\n\nb");
  });

  test("trims the characters that Rust trims, not the ones that only JavaScript trims", () => {
    expect(storedNotes("\u0085 a \u00a0\u3000")).toBe("a");
    expect(storedNotes("\ufeffa")).toBe("\ufeffa");
  });
});

test("notes that wait for an answer are compared with what they were typed on", () => {
  const typed_on = { notes: "- a", revision: "r1" };
  expect(loadedNotes({ notes: "", revision: "" }, { notes: "- a\n- mine", revision: "r2", typed_on }, false)).toEqual(typed_on);
});

describe("sameNotes", () => {
  test("keeps what the user typed when the file has its stored copy", () => {
    expect(sameNotes("- a\n", "- a")).toBe(true);
    expect(sameNotes("## Plan\n- x ", "### Plan\n- x")).toBe(true);
    expect(sameNotes("draft as typed\n", "draft as typed\n")).toBe(true);
    expect(sameNotes("- a\n```\r\n", "- a\n```")).toBe(true);
  });

  test("takes an edit made somewhere else", () => {
    expect(sameNotes("- a", "- a\n- from Obsidian")).toBe(false);
  });
});

describe("loadedNotes", () => {
  const before = { notes: "- a", revision: "1" };
  const disk = { notes: "- a\n- from Obsidian", revision: "2" };

  test("takes the notes that the editor now shows", () => {
    expect(loadedNotes(before, disk, false)).toEqual(disk);
  });

  test("keeps the notes that unsaved edits were typed on", () => {
    expect(loadedNotes(before, disk, true)).toEqual({ notes: "- a", revision: "2" });
  });
});
