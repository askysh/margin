// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import type { AttemptFacts, JobFacts, RollingProgress, SourceSecs } from "./api";
import { awakeLine, audioText, factRows, mainSecs, minutes, rejectLabel, rollingChipHint, rollingNotice, waitLines } from "./facts";

const progress = (extra: Partial<RollingProgress> = {}): RollingProgress => ({
  pieces: 3, failed: 0, covered_secs: 600, compute_secs: 90, redone: 0, stopped: null, behind_secs: 0, recorded_secs: 700, ...extra,
});
const src = (extra: Partial<SourceSecs> = {}): SourceSecs => ({ recording: null, voice: null, system: null, ...extra });
const facts = (extra: Partial<JobFacts> = {}): JobFacts => ({
  version: 1, job_id: "j", margin_version: "0.0.12", core_commit: "c", model: "large-v3-turbo", engine: "whisper", kind: "call",
  recording: { started_at: null, stopped_at: null, audio_secs: src({ voice: 3600, system: 3660 }), at_start: { power_source: null, thermal_state: null }, at_stop: { power_source: null, thermal_state: null } },
  rolling: { on: true, pieces: 4, failed: 0, redone: 0, compute_secs: 10, behind_secs: 0, recorded_secs: 3600, stopped: null, covered_secs: src({ voice: 3000, system: 3000 }) },
  attempts: [],
  audio_left_at_stop: src({ voice: 0, system: 0 }),
  asleep_secs: null,
  ...extra,
});

describe("minutes", () => {
  test("rounds to whole minutes, never below one", () => {
    expect(minutes(0)).toBe("1 minute");
    expect(minutes(89)).toBe("1 minute");
    expect(minutes(90)).toBe("2 minutes");
    expect(minutes(23 * 60 + 20)).toBe("23 minutes");
  });
});

describe("rollingNotice", () => {
  test("says nothing when all is well, or when there is no progress", () => {
    expect(rollingNotice(null)).toBeNull();
    expect(rollingNotice(undefined)).toBeNull();
    expect(rollingNotice(progress())).toBeNull();
  });
  test("stays quiet at 4 minutes and speaks above them", () => {
    expect(rollingNotice(progress({ behind_secs: 240 }))).toBeNull();
    expect(rollingNotice(progress({ behind_secs: 241 }))).toBe("4 minutes of the meeting are not transcribed yet. Margin does them after Stop.");
    expect(rollingNotice(progress({ behind_secs: 612 }))).toContain("10 minutes of the meeting");
  });
  test("says that it stopped, even when it is not behind", () => {
    expect(rollingNotice(progress({ stopped: "3 pieces failed in a row" }))).toContain("stopped");
    expect(rollingNotice(progress({ stopped: "x", behind_secs: 900 }))).toContain("stopped");
  });
  test("says that it waits for the last meeting, not that Stop does it", () => {
    const waiting = progress({ waiting: true, behind_secs: 900 });
    expect(rollingNotice(waiting)).toBe("Margin is still transcribing your last meeting. It catches up on this one after that.");
    expect(rollingChipHint(waiting)).toBe("Margin catches up after your last meeting is transcribed.");
    expect(rollingNotice(progress({ waiting: true, stopped: "x" }))).toContain("stopped");
  });
  test("the chip hint follows the same thresholds", () => {
    expect(rollingChipHint(progress({ behind_secs: 240 }))).toBeNull();
    expect(rollingChipHint(progress({ behind_secs: 300 }))).toContain("5 minutes");
    expect(rollingChipHint(progress({ stopped: "x" }))).toContain("stopped");
  });
});

describe("mainSecs", () => {
  test("a call takes the larger of voice and system, with one source missing too", () => {
    expect(mainSecs("call", src({ voice: 100, system: 300, recording: 5 }))).toBe(300);
    expect(mainSecs("call", src({ voice: 100 }))).toBe(100);
    expect(mainSecs("call", src({ recording: 50 }))).toBe(50);
  });
  test("a meeting in person takes the recording", () => {
    expect(mainSecs("in-person", src({ recording: 900, voice: 5000 }))).toBe(900);
    expect(mainSecs(null, src())).toBeNull();
  });
});

describe("waitLines", () => {
  test("nothing for no facts or a short wait", () => {
    expect(waitLines(null)).toEqual([]);
    expect(waitLines(facts({ audio_left_at_stop: src({ voice: 300, system: 300 }) }))).toEqual([]);
  });
  test("the audio left, for a call, from the larger side", () => {
    const l = waitLines(facts({ audio_left_at_stop: src({ voice: 600, system: 1400 }) }));
    expect(l[0]).toBe("About 23 minutes of audio were left to transcribe at Stop.");
  });
  test("a meeting in person uses the recording", () => {
    const l = waitLines(facts({ kind: "in-person", audio_left_at_stop: src({ recording: 3600 }) }));
    expect(l[0]).toBe("About 60 minutes of audio were left to transcribe at Stop.");
  });
  test("says why: off, stopped, behind", () => {
    const left = src({ voice: 1000, system: 1000 });
    const rolling = facts().rolling;
    expect(waitLines(facts({ audio_left_at_stop: left, rolling: { ...rolling, on: false } }))[1]).toContain("was off");
    expect(waitLines(facts({ audio_left_at_stop: left, rolling: { ...rolling, stopped: "x" } }))[1]).toContain("stopped");
    expect(waitLines(facts({ audio_left_at_stop: left, rolling: { ...rolling, behind_secs: 500 } }))[1]).toContain("keep up");
    expect(waitLines(facts({ audio_left_at_stop: left })).length).toBe(1);
  });
  test("no reason without a long wait", () => {
    const rolling = { ...facts().rolling, on: false };
    expect(waitLines(facts({ rolling }))).toEqual([]);
  });
  test("time asleep above one minute, with null and the edge", () => {
    expect(waitLines(facts({ asleep_secs: null }))).toEqual([]);
    expect(waitLines(facts({ asleep_secs: 60 }))).toEqual([]);
    expect(waitLines(facts({ asleep_secs: 61 }))).toEqual(["The Mac was asleep for 1 minute of this."]);
    expect(waitLines(facts({ asleep_secs: 2400 }))).toEqual(["The Mac was asleep for 40 minutes of this."]);
    expect(waitLines(facts({ asleep_secs: 2400 }), "PC")[0]).toContain("The PC was asleep");
  });
  test("a computer that is too slow for the model: the speed, a faster model, and a time", () => {
    const left = src({ voice: 1800, system: 1800 });
    const slow = waitLines(facts({ audio_left_at_stop: left, compute_per_sec: 3.6 }), "PC").at(-1);
    expect(slow).toBe("Best needs about 3.6 minutes for each minute of speech on this PC. Balanced is faster. The words that are left can take up to about 4 hours.");
    expect(waitLines(facts({ audio_left_at_stop: left, compute_per_sec: 0.4 })).length).toBe(1);
    expect(waitLines(facts({ audio_left_at_stop: left, compute_per_sec: null })).length).toBe(1);
  });
  test("a job that started again after a stall says so", () => {
    const attempt = (error_kind: string | null): AttemptFacts => ({ number: 1, started_at: "", ended_at: null, wall_secs: null, asleep_secs: null, outcome: null, error_kind, stages: [], checkpoint: { offered: 0, accepted: 0, rejected: 0, covered_secs: 0, audio_secs: 0, rejected_by_reason: {} } });
    expect(waitLines(facts({ attempts: [attempt("transcribe.stalled"), attempt(null)] }))).toEqual(["The try before this one made no progress, so Margin stopped it and started again."]);
    expect(waitLines(facts({ attempts: [attempt("transcribe.stalled")] }))).toEqual([]);
  });
  test("a null left figure gives no line", () => {
    expect(waitLines(facts({ audio_left_at_stop: src() }))).toEqual([]);
  });
});

describe("awakeLine", () => {
  test("names the lid on a Mac", () => {
    expect(awakeLine("Mac")).toBe("Margin keeps your Mac awake until this is done. Closing the lid pauses it.");
    expect(awakeLine("PC")).toContain("your PC awake");
  });
});

describe("audioText", () => {
  test("a call and a meeting in person", () => {
    expect(audioText("call", src({ voice: 3600, system: 3660 }))).toBe("Microphone 1h, Call audio 1h 1m");
    expect(audioText("in-person", src({ recording: 1800 }))).toBe("Recording 30m");
    expect(audioText("call", src())).toBeNull();
  });
});

describe("factRows", () => {
  test("none for no facts", () => {
    expect(factRows(null)).toEqual([]);
  });
  test("a clean call gives model, audio and coverage", () => {
    const rows = factRows(facts());
    expect(rows.map((r) => r.label)).toEqual(["Model", "Audio", "During the meeting"]);
    expect(rows[2].lines[0]).toBe("Covered 50m of 1h 1m.");
  });
  test("each reason name has a plain label, and an older free text shows as it is", () => {
    expect(rejectLabel("not_group_boundary")).toBe("edges not at a decode-group boundary");
    expect(rejectLabel("other")).toBe("other reason");
    expect(rejectLabel("different transcription settings")).toBe("different transcription settings");
  });
  test("pieces, reasons, sleep, power and heat", () => {
    const f = facts({
      asleep_secs: 2400,
      recording: { ...facts().recording, at_start: { power_source: "ac", thermal_state: "nominal" }, at_stop: { power_source: "battery", thermal_state: "serious" } },
      attempts: [{
        number: 1, started_at: "", ended_at: null, wall_secs: 3720, asleep_secs: 2400, outcome: "complete", error_kind: null,
        stages: [{ state: "transcribing", stage: null, started_at: "", ended_at: null, wall_secs: 3000, asleep_secs: null }],
        checkpoint: { offered: 12, accepted: 11, rejected: 1, covered_secs: 0, audio_secs: 0, rejected_by_reason: { settings_or_hints: 1 } },
      }],
    });
    const byLabel = Object.fromEntries(factRows(f).map((r) => [r.label, r.lines]));
    expect(byLabel["Processing"][0]).toBe("complete in 1h 2m (40 minutes asleep).");
    expect(byLabel["Processing"][1]).toBe("Transcribing 50m.");
    expect(byLabel["Processing"][2]).toBe("12 pieces offered, 11 accepted, 1 refused (1 settings or hints changed).");
    expect(byLabel["Asleep"]).toEqual(["The Mac was asleep for 40 minutes."]);
    expect(byLabel["At Start"]).toEqual(["Power plugged in, heat normal."]);
    expect(byLabel["At Stop"]).toEqual(["Power on battery, heat serious."]);
  });
  test("rolling off, and null values leave rows out", () => {
    const f = facts({ model: null, rolling: { ...facts().rolling, on: false }, recording: { ...facts().recording, audio_secs: src() } });
    const rows = factRows(f);
    expect(rows.map((r) => r.label)).toEqual(["During the meeting"]);
    expect(rows[0].lines).toEqual(["Transcribe during the meeting was off."]);
  });
  test("a stopped rolling run says why", () => {
    const rows = factRows(facts({ rolling: { ...facts().rolling, stopped: "the model file is gone", failed: 3, redone: 1 } }));
    expect(rows[2].lines).toContain("3 failed, 1 done again.");
    expect(rows[2].lines).toContain("Stopped: the model file is gone.");
  });
  test("two adjacent stages with one label are one step with the summed time", () => {
    const attempt = (stages: AttemptFacts["stages"]): AttemptFacts => ({
      number: 1, started_at: "", ended_at: null, wall_secs: null, asleep_secs: null, outcome: null, error_kind: null, stages,
      checkpoint: { offered: 0, accepted: 0, rejected: 0, covered_secs: 0, audio_secs: 0, rejected_by_reason: {} },
    });
    const stage = (state: string, wall_secs: number | null): AttemptFacts["stages"][number] => ({
      state, stage: null, started_at: "", ended_at: null, wall_secs, asleep_secs: null,
    });
    const lines = (a: AttemptFacts) => factRows(facts({ attempts: [a] }))[3].lines;
    expect(lines(attempt([stage("transcribing", 1800), stage("transcript-only", 1200)]))).toEqual(["Transcribing 50m."]);
    expect(lines(attempt([stage("transcribing", 1800), stage("transcript-only", 1200), stage("diarizing", 300)]))).toEqual([
      "Transcribing 50m, Telling speakers apart 5m.",
    ]);
  });
  test("a label that repeats with another between stays as two rows", () => {
    const stages: AttemptFacts["stages"] = [
      { state: "transcribing", stage: null, started_at: "", ended_at: null, wall_secs: 600, asleep_secs: null },
      { state: "diarizing", stage: null, started_at: "", ended_at: null, wall_secs: 300, asleep_secs: null },
      { state: "transcribing", stage: null, started_at: "", ended_at: null, wall_secs: 600, asleep_secs: null },
    ];
    const f = facts({
      attempts: [{ number: 1, started_at: "", ended_at: null, wall_secs: null, asleep_secs: null, outcome: null, error_kind: null, stages,
        checkpoint: { offered: 0, accepted: 0, rejected: 0, covered_secs: 0, audio_secs: 0, rejected_by_reason: {} } }],
    });
    expect(factRows(f)[3].lines).toEqual(["Transcribing 10m, Telling speakers apart 5m, Transcribing 10m."]);
  });
  test("a stage with no time is left out, and the stages on each side still merge", () => {
    const stages: AttemptFacts["stages"] = [
      { state: "transcribing", stage: null, started_at: "", ended_at: null, wall_secs: 600, asleep_secs: null },
      { state: "transcribing", stage: null, started_at: "", ended_at: null, wall_secs: null, asleep_secs: null },
      { state: "transcribing", stage: null, started_at: "", ended_at: null, wall_secs: 600, asleep_secs: null },
    ];
    const f = facts({
      attempts: [{ number: 1, started_at: "", ended_at: null, wall_secs: null, asleep_secs: null, outcome: null, error_kind: null, stages,
        checkpoint: { offered: 0, accepted: 0, rejected: 0, covered_secs: 0, audio_secs: 0, rejected_by_reason: {} } }],
    });
    expect(factRows(f)[3].lines).toEqual(["Transcribing 20m."]);
  });
});
