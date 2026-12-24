// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import { isRawSpeaker, learnHome, rowTime, searchResponse, speakerNames, tildify, withoutPatch } from "./util";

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
  test("shows UNKNOWN as Unknown speaker and keeps the other numbers", () => {
    const names = speakerNames(["SPEAKER_0", "UNKNOWN", "SPEAKER_2"]);
    expect([...names.values()]).toEqual(["Speaker 1", "Unknown speaker", "Speaker 3"]);
    expect(isRawSpeaker("UNKNOWN")).toBe(true);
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

describe("rowTime", () => {
  // Thursday, 24 December 2026, local time.
  const now = new Date(2026, 11, 24, 18, 0);
  const at = (day: number, month = 11) => new Date(2026, month, day, 11, 45).toISOString();

  test("Today and Yesterday need only the time", () => {
    expect(rowTime(at(24), now)).not.toContain(" · ");
    expect(rowTime(at(23), now)).not.toContain(" · ");
  });

  test("This week says the weekday", () => {
    const tuesday = new Intl.DateTimeFormat(undefined, { weekday: "short" }).format(new Date(2026, 11, 22));
    expect(rowTime(at(22), now).startsWith(`${tuesday} · `)).toBe(true);
  });

  test("a month group says the day of the month", () => {
    expect(rowTime(at(3), now)).toContain("3");
    expect(rowTime(at(3), now)).toContain(" · ");
    expect(rowTime(at(14, 10), now)).toContain("14");
  });

  test("a meeting with no date or a bad date shows nothing", () => {
    expect(rowTime(null, now)).toBe("");
    expect(rowTime("not a date", now)).toBe("");
  });
});
