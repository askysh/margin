// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import type { Folder, Job, JobState, MeetingSummary } from "./api";
import { ALL, HIDDEN, NOT_SORTED, type Place } from "./folders";
import { homeList as listOf } from "./home";

// Thursday, 24 December 2026, local time.
const now = new Date(2026, 11, 24, 18, 0);
const on = (day: number, hour = 11) => new Date(2026, 11, day, hour, 0).toISOString();

const meeting = (path: string, date: string | null, folder = ""): MeetingSummary => ({
  path, title: path, date, duration: "32m 10s", kind: "meeting", status: null, snippet: "", people: [], folder,
});

const job = (id: string, state: JobState, extra: Partial<Job> = {}): Job => ({
  id, title: null, state, stage: null, output_path: null, created_at: on(24, 12), error: null, draft: null,
  recording_started_at: null, recording_finished_at: null, ready_at: null, dismissed: false, ...extra,
});

const folder = (id: string, on_home = true): Folder => ({ id, name: id, color: "clay", rules: [], claude: null, on_home });
const homeList = (meetings: MeetingSummary[], jobs: Job[], at: Date, place: Place = ALL, folders: Folder[] = []) => listOf(meetings, jobs, at, place, folders);

const keys = (rows: { key: string }[]) => rows.map((r) => r.key);

describe("homeList", () => {
  test("lists the meetings of today, newest first", () => {
    const list = homeList([meeting("a", on(24, 9)), meeting("b", on(24, 15)), meeting("c", on(23))], [], now);
    expect(keys(list.today)).toEqual(["b", "a"]);
    expect(list.recent).toEqual([]);
    expect(list.today[0]).toMatchObject({ state: "ready", length: "32m 10s", open: { type: "meeting", path: "b" } });
  });

  test("never shows a hidden meeting, also not while it is processed", () => {
    const hidden = meeting("h", on(24), "hidden");
    const list = homeList([hidden, meeting("a", on(24))], [job("j", "diarizing", { output_path: "h" })], now);
    expect(keys(list.today)).toEqual(["a"]);
    expect(keys(homeList([meeting("h", on(20), "hidden")], [], now).recent)).toEqual([]);
  });

  test("shows the last few meetings on a day with none", () => {
    const meetings = [23, 22, 21, 20, 19, 18].map((d) => meeting(`m${d}`, on(d)));
    const list = homeList(meetings, [], now);
    expect(list.today).toEqual([]);
    expect(keys(list.recent)).toEqual(["m23", "m22", "m21", "m20"]);
  });

  test("marks a meeting that is still being processed, and lists it once", () => {
    const list = homeList([meeting("a", on(24))], [job("j", "diarizing", { output_path: "a" })], now);
    expect(keys(list.today)).toEqual(["a"]);
    expect(list.today[0].state).toBe("processing");
  });

  test("shows a recording that has no file yet, with its length", () => {
    const j = job("j", "transcribing", { recording_started_at: on(24, 10), recording_finished_at: on(24, 11) });
    const list = homeList([], [j], now);
    expect(list.today).toHaveLength(1);
    expect(list.today[0]).toMatchObject({ title: "New meeting", length: "1h", state: "processing", open: { type: "processing", jobId: "j" } });
  });

  test("leaves out a job that is done or dismissed, and keeps a failed one", () => {
    expect(homeList([], [job("a", "complete"), job("b", "failed", { dismissed: true })], now).today).toEqual([]);
    expect(homeList([], [job("c", "failed")], now).today[0].state).toBe("failed");
  });

  test("keeps a job of another day that still works, also with no meeting today", () => {
    const list = homeList([meeting("a", on(23))], [job("j", "transcribing", { created_at: on(23, 23) })], now);
    expect(keys(list.today)).toEqual(["j"]);
    expect(keys(list.recent)).toEqual(["a"]);
  });
});

describe("the home page of a folder", () => {
  const folders = [folder("w"), folder("p", false)];
  const today = [meeting("work", on(24, 15), "w"), meeting("own", on(24, 14), "p"), meeting("loose", on(24, 13)), meeting("secret", on(24, 12), HIDDEN)];
  const page = (place: Place, meetings = today, jobs: Job[] = []) => homeList(meetings, jobs, now, place, folders);

  test("lists the meetings of its place only", () => {
    expect(keys(page("w").today)).toEqual(["work"]);
    expect(keys(page(NOT_SORTED).today)).toEqual(["loose"]);
    expect(keys(page(HIDDEN).today)).toEqual(["secret"]);
  });

  test("a folder with the switch off is not on All meetings, and has its own page", () => {
    expect(keys(page(ALL).today)).toEqual(["work", "loose"]);
    expect(keys(page("p").today)).toEqual(["own"]);
    expect(keys(page(ALL, [meeting("old", on(20), "p"), meeting("older", on(19), "w")]).recent)).toEqual(["older"]);
  });

  test("shows the last meetings of the folder when today has none", () => {
    const list = page("w", [meeting("a", on(23), "p"), meeting("b", on(22), "w"), meeting("c", on(21), "w")]);
    expect(list.today).toEqual([]);
    expect(keys(list.recent)).toEqual(["b", "c"]);
    expect(page("w", [])).toEqual({ today: [], recent: [] });
  });

  test("a recording that is processed shows where it goes, with and without a file", () => {
    const to = (folder: string | null) => job("j", "transcribing", { folder });
    expect(keys(page("w", [], [to("w")]).today)).toEqual(["j"]);
    expect(keys(page(NOT_SORTED, [], [to("w")]).today)).toEqual([]);
    expect(keys(page(ALL, [], [to("p")]).today)).toEqual([]);
    for (const place of [ALL, NOT_SORTED]) expect(keys(page(place, [], [to(null)]).today)).toEqual(["j"]);
    const written = [job("j", "diarizing", { output_path: "loose", folder: "w" })];
    expect(keys(page("w", today, written).today)).toEqual(["work", "loose"]);
    expect(keys(page(NOT_SORTED, today, written).today)).toEqual([]);
  });

  test("the place of the file wins over what a job says, so a hidden meeting stays hidden", () => {
    const failed = [job("j", "failed", { output_path: "secret", folder: "w" })];
    expect(keys(page("w", today, failed).today)).toEqual(["work"]);
    expect(keys(page(HIDDEN, today, failed).today)).toEqual(["secret"]);
  });
});
