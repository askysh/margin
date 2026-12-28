// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import type { MeetingDetail, Speaker } from "./api";
import { meetingMarkdown, transcriptMarkdown } from "./meetingMarkdown";
import { bySpeaker, fileName, hasJoined, isRawSpeaker, learnHome, rowTime, searchResponse, singleLine, speakerNames, tildify, withoutPatch } from "./util";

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

describe("speakers", () => {
  const person = (display: string, labels: string[], name: string | null = null, unsure = false): Speaker => ({ label: labels[0], labels, name, display, unsure, you: display === "You", place: null, turns: labels.length });
  const line = (speaker: string | null, ts: string) => ({ speaker, ts, text: "hello", source: null });
  const meeting = {
    title: "T", date: null, duration: null, attendees: [], action_items: [],
    sections: [{ heading: "Summary", body: "SPEAKER_2 sends the deck. SPEAKER_20 waits. The SYSTEM is down." }],
    transcript: [line("SPEAKER_0", "0:00"), line("MICROPHONE", "0:05"), line("SPEAKER_2", "0:09"), line("SYSTEM", "0:12"), line(null, "0:15")],
    speakers: [person("You", ["SPEAKER_0", "MICROPHONE"]), person("Speaker 1", ["SPEAKER_2", "SYSTEM"])],
  } as unknown as MeetingDetail;

  test("every label of a person has the person's name", () => {
    expect([...speakerNames(meeting.speakers)]).toEqual([["SPEAKER_0", "You"], ["MICROPHONE", "You"], ["SPEAKER_2", "Speaker 1"], ["SYSTEM", "Speaker 1"]]);
    expect(isRawSpeaker("UNKNOWN")).toBe(true);
  });

  test("the lines of a person have one label, so the name shows once", () => {
    const m = bySpeaker(meeting, false);
    expect(m.transcript.map((t) => t.speaker)).toEqual(["SPEAKER_0", "SPEAKER_0", "SPEAKER_2", "SPEAKER_2", null]);
    expect(meeting.transcript[1].speaker).toBe("MICROPHONE");
  });

  test("Copy uses the names that the view shows", () => {
    const m = bySpeaker(meeting, false);
    const names = speakerNames(m.speakers);
    expect(transcriptMarkdown(m, names)).toBe("[You 0:00] hello\n[You 0:05] hello\n[Speaker 1 0:09] hello\n[Speaker 1 0:12] hello\n[0:15] hello");
    expect(meetingMarkdown(m, names, "")).toContain("## Summary\n\nSpeaker 1 sends the deck. SPEAKER_20 waits. The SYSTEM is down.");
  });

  test("Copy leaves out what was on the screen", () => {
    const old = { heading: "Screens", body: "### 10:32:15 · zoom.us\n\n![Screen at 10:32](T.screens/103215.png)\n\n> old secret" };
    const own = { heading: "Screens", body: "Two screens in the room." };
    const screens = { folder: "/audio/screens/job-1", text: "> new secret" };
    const copied = meetingMarkdown({ ...meeting, sections: [...meeting.sections, old, own], screens }, new Map(), "");
    expect(copied).not.toContain("secret");
    expect(copied).toContain("Two screens in the room.");
  });

  test("the user can look at each label of the file", () => {
    expect(hasJoined(meeting)).toBe(true);
    const m = bySpeaker(meeting, true);
    expect(m.speakers.map((s) => [s.display, s.labels, s.turns])).toEqual(["SPEAKER_0", "MICROPHONE", "SPEAKER_2", "SYSTEM"].map((l) => [l, [l], 1]));
    expect(m.transcript).toEqual(meeting.transcript);
    expect(hasJoined(m)).toBe(false);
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

test("the file name of a path, on macOS and on Windows", () => {
  expect(fileName("/Users/maya/Meetings/2026-11-05-launch.md")).toBe("2026-11-05-launch.md");
  expect(fileName("C:\\Users\\maya\\Meetings\\2026-11-05-launch.md")).toBe("2026-11-05-launch.md");
  expect(fileName("2026-11-05-launch.md")).toBe("2026-11-05-launch.md");
});
