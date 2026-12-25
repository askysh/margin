// Run with `bun test`. The zone is fixed, so the results do not depend on the Mac.
import { describe, expect, test } from "bun:test";
import { daysText, durationSecs, durationText, eventTime, playerSecs, readyNote, readyText, span, stoppedText, whenParts } from "./times";

const zone = { locale: "en-GB", timeZone: "Asia/Kolkata" };
const times = (started: string | null, stopped: string | null, ready: string | null) => ({
  recording_started_at: started,
  recording_finished_at: stopped,
  ready_at: ready,
});

describe("daysText", () => {
  const now = new Date(2026, 11, 24);

  test("names one day, a range and a whole month", () => {
    expect(daysText("2026-12-15", "2026-12-15", now, zone)).toBe("on Tue 15 Dec");
    expect(daysText("2026-12-14", "2026-12-20", now, zone)).toBe("from 14 Dec to 20 Dec");
    expect(daysText("2026-05-01", "2026-05-31", now, zone)).toBe("in May");
    // Part of a month is a range, also when it starts on the first.
    expect(daysText("2026-12-01", "2026-12-24", now, zone)).toBe("from 1 Dec to 24 Dec");
  });

  test("says the year when it is not this one", () => {
    expect(daysText("2025-12-30", "2025-12-30", now, zone)).toContain("2025");
    expect(daysText("2025-12-01", "2025-12-31", now, zone)).toBe("in December 2025");
  });
});

describe("span", () => {
  test("writes durations as core does", () => {
    expect(span(48_000)).toBe("48s");
    expect(span(252_000)).toBe("4m 12s");
    expect(span(240_000)).toBe("4m");
    expect(span((2 * 3600 + 36 * 60 + 20) * 1000)).toBe("2h 36m");
    expect(span(3600_000)).toBe("1h");
    expect(span(400)).toBe("0s");
    expect(span(-5000)).toBe("0s");
  });
});

describe("whenParts", () => {
  test("shows the start and the Stop time", () => {
    const t = times("2026-11-10T11:31:00+05:30", "2026-11-10T12:24:03+05:30", null);
    expect(whenParts("2026-11-10T11:31:00+05:30", t, zone)).toEqual(["Tue 10 Nov", "11:31 – 12:24"]);
    expect(whenParts(null, t, { locale: "en-US", timeZone: "Asia/Kolkata" })).toEqual(["Tue, Nov 10", "11:31 AM – 12:24 PM"]);
  });

  test("shows one time for a recording inside one minute", () => {
    const t = times("2026-11-10T10:37:05+05:30", "2026-11-10T10:37:31+05:30", null);
    expect(whenParts(null, t, zone)).toEqual(["Tue 10 Nov", "10:37"]);
  });

  test("names the day of a Stop after midnight", () => {
    const t = times("2026-11-10T23:40:00+05:30", "2026-11-11T00:20:00+05:30", null);
    expect(whenParts(null, t, zone)).toEqual(["Tue 10 Nov", "23:40 – Wed 11 Nov, 0:20"]);
  });

  test("shows less, not a guess, when the record has less", () => {
    expect(whenParts("2026-11-10T11:31:00+05:30", null, zone)).toEqual(["Tue 10 Nov", "11:31"]);
    expect(whenParts("2026-11-10T11:31:00+05:30", times(null, null, null), zone)).toEqual(["Tue 10 Nov", "11:31"]);
    // A Stop before the start is a broken clock: no Stop time.
    expect(whenParts(null, times("2026-11-10T11:31:00+05:30", "2026-11-10T11:00:00+05:30", null), zone)).toEqual(["Tue 10 Nov", "11:31"]);
    expect(whenParts(null, null, zone)).toEqual([]);
    expect(whenParts("not a date", null, zone)).toEqual([]);
  });
});

describe("readyText", () => {
  test("says when the meeting was ready and how long after Stop", () => {
    const t = times("2026-11-10T11:31:00+05:30", "2026-11-10T12:24:03+05:30", "2026-11-10T15:00:41+05:30");
    expect(readyText(t, zone)).toBe("Ready at 15:00 · 2h 36m after Stop");
    expect(readyText(t, { locale: "en-US", timeZone: "Asia/Kolkata" })).toBe("Ready at 3:00 PM · 2h 36m after Stop");
  });

  test("names the day when it was ready on another day", () => {
    const t = times(null, "2026-11-10T23:50:00+05:30", "2026-11-11T00:05:30+05:30");
    expect(readyText(t, zone)).toBe("Ready at Wed 11 Nov, 0:05 · 15m 30s after Stop");
  });

  test("is null without a Stop time or a ready time", () => {
    expect(readyText(null, zone)).toBeNull();
    expect(readyText(times(null, null, "2026-11-10T15:00:41+05:30"), zone)).toBeNull();
    expect(readyText(times(null, "2026-11-10T12:24:03+05:30", null), zone)).toBeNull();
    expect(readyText(times(null, "2026-11-10T12:24:03+05:30", "2026-11-10T12:00:00+05:30"), zone)).toBeNull();
  });
});

describe("stoppedText", () => {
  test("counts the time since Stop", () => {
    const stop = "2026-11-10T12:24:03+05:30";
    const now = new Date(stop).getTime() + 252_000;
    expect(stoppedText(stop, now, zone)).toBe("Stopped at 12:24 · 4m 12s ago");
    expect(stoppedText(stop, now + 86_400_000, zone)).toBe("Stopped at Tue 10 Nov, 12:24 · 24h 4m ago");
    expect(stoppedText(null, now, zone)).toBeNull();
  });
});

describe("eventTime", () => {
  test("takes the clock time of a calendar event", () => {
    expect(eventTime("2026-11-27 10:30", { locale: "en-GB" })).toBe("10:30");
    expect(eventTime("2026-11-27 09:05", { locale: "en-US" }).replace(/\s/g, " ")).toBe("9:05 AM");
  });
  test("is empty when the text has no time", () => {
    expect(eventTime("")).toBe("");
    expect(eventTime("tomorrow")).toBe("");
    expect(eventTime("2026-11-27")).toBe("");
  });
});

describe("a duration from the meeting file", () => {
  test("reads the forms that core and the minutes CLI write", () => {
    expect(durationSecs("35m 4s")).toBe(2104);
    expect(durationSecs("1h 12m")).toBe(4320);
    expect(durationSecs("18s")).toBe(18);
    for (const other of ["", "  ", null, undefined, "about an hour", "35"]) expect(durationSecs(other)).toBeNull();
  });

  test("shows hours, and leaves other text as it is", () => {
    expect(durationText("72m 4s")).toBe("1h 12m");
    expect(durationText("35m 4s")).toBe("35m 4s");
    expect(durationText("about an hour")).toBe("about an hour");
    expect(durationText(null)).toBe("");
  });

  test("the player uses it until the audio gives a real length", () => {
    expect(playerSecs(0, 2104)).toBe(2104);
    expect(playerSecs(NaN, 2104)).toBe(2104);
    expect(playerSecs(Infinity, 2104)).toBe(2104);
    expect(playerSecs(2103.5, 2104)).toBe(2103.5);
    expect(playerSecs(0, null)).toBe(0);
  });
});

describe("readyNote", () => {
  const zone = { locale: "en-US", timeZone: "UTC" };
  const times = (readyAt: string) => ({ recording_started_at: "2026-12-24T14:00:00Z", recording_finished_at: "2026-12-24T14:30:00Z", ready_at: readyAt });
  const at = (iso: string) => Date.parse(iso);

  test("a meeting that got ready in the last few minutes says so at the top", () => {
    const note = readyNote(times("2026-12-24T14:32:00Z"), at("2026-12-24T14:36:00Z"), zone);
    expect(note).toEqual({ line: "Ready at 2:32 PM, 2m after Stop", detail: null });
  });

  test("later the ready time is in Details", () => {
    const note = readyNote(times("2026-12-24T14:32:00Z"), at("2026-12-24T18:00:00Z"), zone);
    expect(note).toEqual({ line: null, detail: "At 2:32 PM, 2m after Stop" });
  });

  test("a wait of more than 10 minutes stays at the top", () => {
    expect(readyNote(times("2026-12-24T14:40:00Z"), at("2026-12-30T09:00:00Z"), zone).line).toBeNull();
    expect(readyNote(times("2026-12-24T14:41:00Z"), at("2026-12-30T09:00:00Z"), zone).line).toBe("Ready at 2:41 PM, 11m after Stop");
  });

  test("a meeting with no ready time shows none", () => {
    expect(readyNote(null, 0, zone)).toEqual({ line: null, detail: null });
  });
});
