// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import { isRawSpeaker, learnHome, searchResponse, singleLine, speakerNames, tildify, withoutPatch } from "./util";

describe("withoutPatch", () => {
  const base = { model: "small", language: "en", name: "A" };

  test("puts a refused change back", () => {
    const current = { ...base, model: "large" };
    expect(withoutPatch(current, { model: "large" }, base)).toEqual(base);
  });

  test("keeps a later change to the same key and other keys", () => {
    const current = { ...base, model: "tiny", name: "B" };
    expect(withoutPatch(current, { model: "large" }, base)).toEqual({ ...base, model: "tiny", name: "B" });
  });
});

describe("speakerNames", () => {
  test("shows UNKNOWN as Unknown speaker, and it takes no number", () => {
    const names = speakerNames(["SPEAKER_0", "UNKNOWN", "SPEAKER_2"]);
    expect([...names.values()]).toEqual(["Speaker 1", "Unknown speaker", "Speaker 2"]);
    expect(isRawSpeaker("UNKNOWN")).toBe(true);
  });

  test("a rename never renumbers the others, also not a rename of UNKNOWN", () => {
    expect([...speakerNames(["Daniel", "UNKNOWN", "SPEAKER_2"]).values()]).toEqual(["Daniel", "Unknown speaker", "Speaker 2"]);
    expect([...speakerNames(["SPEAKER_0", "Daniel", "SPEAKER_2"], ["Daniel"]).values()]).toEqual(["Speaker 1", "Daniel", "Speaker 2"]);
  });
});

describe("singleLine", () => {
  test("a pasted title stays on one line", () => {
    expect(singleLine("Weekly\r\n  sync\nand plan")).toBe("Weekly sync and plan");
    expect(singleLine("Weekly  sync ")).toBe("Weekly  sync ");
  });
});

describe("tildify", () => {
  test("replaces a recognizable home", () => {
    expect(tildify("/Users/user/Documents/Meetings")).toBe("~/Documents/Meetings");
    expect(tildify("/home/user/notes")).toBe("~/notes");
    expect(tildify("C:\\Users\\user\\Meetings")).toBe("~\\Meetings");
  });

  test("leaves a path outside the home, and a longer name that only starts with it", () => {
    expect(tildify("/Volumes/Work/Meetings", "/Users/user")).toBe("/Volumes/Work/Meetings");
    expect(tildify("/Users/username/Meetings", "/Users/user")).toBe("/Users/username/Meetings");
  });

  test("an explicit home wins over the guess", () => {
    expect(tildify("/var/folders/x/home/Documents/Meetings", "/var/folders/x/home")).toBe("~/Documents/Meetings");
  });

  test("learns an unrecognizable home from the default meetings folder", () => {
    learnHome("/var/folders/x/home/Documents/Meetings");
    expect(tildify("/var/folders/x/home/Documents/Meetings")).toBe("~/Documents/Meetings");
    expect(tildify("/var/folders/x/home")).toBe("~");
    expect(tildify("/var/folders/x/homework")).toBe("/var/folders/x/homework");
    // A recognizable shape wins over the learned home.
    expect(tildify("/Users/user/Documents")).toBe("~/Documents");
    // A recognizable default folder (Windows with Documents in OneDrive) teaches nothing.
    learnHome("C:\\Users\\user\\OneDrive\\Documents\\Meetings");
    expect(tildify("/var/folders/x/home/Documents/Meetings")).toBe("/var/folders/x/home/Documents/Meetings");
  });
});

describe("searchResponse", () => {
  const hit = { path: "/a.md", excerpt: "x" };

  test("reads the answer with a corrected spelling", () => {
    expect(searchResponse({ hits: [hit], corrected: "warranty" })).toEqual({ hits: [hit], corrected: "warranty" });
  });

  test("treats null and a missing field as no correction", () => {
    expect(searchResponse({ hits: [hit], corrected: null }).corrected).toBeNull();
    expect(searchResponse({ hits: [hit] }).corrected).toBeNull();
    expect(searchResponse({ hits: [], corrected: "" }).corrected).toBeNull();
  });

  test("accepts the bare list of an older backend", () => {
    expect(searchResponse([hit])).toEqual({ hits: [hit], corrected: null });
  });
});
